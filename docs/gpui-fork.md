# GPUI dependency: upstream + a local patch set

Clarion does **not** vendor GPUI and does **not** depend on a long-lived fork.
The build uses upstream [`zed-industries/gpui`](https://github.com/zed-industries/gpui)
at a pinned revision plus the small patch set in `third_party/gpui/`.

- Upstream rev: `941d56ef9da5ae21a2b4b3fb03d7d41d0e530c7f` (main, 2026-12-30; crates.io latest release is still v0.3.0)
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
| `0008-cap-dispatcher-workers.patch` | `fix/dispatcher-worker-cap` |

## Lifecycle

1. Open one PR per `feat/*` branch against `zed-industries/gpui`.
2. When a PR lands: delete its patch file, bump `BASE`'s `rev` to the upstream
   commit that contains it, and rebuild with `--force`. Every bump must also
   answer the three upgrade questions in
   [`gpui-upgrade-checklist.md`](gpui-upgrade-checklist.md).
3. When all needed patches have landed, remove `third_party/gpui` and
   `scripts/prepare-gpui.py`, and depend on upstream directly.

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

## Recent upstream changes

The 2026-12-30 sync (`941d56ef`) folds the hover style layout/paint state into
GPUI's `window/hover.rs` and removes `ElementHoverState`; hover backgrounds and
layout colors now stay in step after scrolls, overlays and taps, and
`group_hover` no longer needs a separate mouse-move listener. The scheduler
refactor (`00766835`) moves local futures into `!Send` `LocalSession`s and
`TestDriver`; application task spawning through `App`/`Window`/executors is
unchanged, but tests must move `BackgroundExecutor::{advance_clock,tick,
run_until_parked}` calls to `TestAppContext`/`VisualTestContext` (Clarion updated
three `advance_clock` sites). Cached-view copies now get a distinct
`ElementId::ViewCopy` identity, `on_drop` guards dropped during an update run
after it, Wayland keeps its event loop alive during blocking clipboard sends,
`WindowOptions::icon` is honored on Wayland, long timers no longer overflow,
and `#[non_exhaustive]` was removed from GPUI public types. The eight local
patches all remain necessary; `0001`/`0002`/`0008` were rebased onto upstream
context changes, while `0007` still adds `on_file_drop_ended` (the hover rewrite
kept `mouse_listeners`). No Clarion image/SVG cache changes were needed.

The 2026-12-29 sync (`20a819b7`) fixed `ObjectFit` bounds, pointer hover
outside windows, far-edge tooltips, `prompt_for_paths` starting directories,
SVG display-size fitting, styled-text font overrides and several platform/IO
cases. Settings now passes `starting_directory` for wallpaper pickers; tests use
`TestAppContext::advance_clock` and mutable visual contexts. The eight patches
applied unchanged.

The 2026-12-24 sync (`cdd4e3f8`) moved the scheduler onto the `Veykril/async-task`
fork, deprecated driving the test scheduler through `BackgroundExecutor`, and
improved SVG display-size fitting, color rounding, shadow corner radii and
subpixel glyph positioning. The eight patches applied unchanged. The Shell's
`SvgRenderer`/`img()` paths benefit from the rendering fixes without code
changes; the new git dependency is recorded in `Cargo.lock`.

The 2026-12-23 sync (`f1443927`) split task draining from display ticks in the
test platform, added `ClipboardKind` selection, and kept `open_window_sync`
private, so `0003-open-window-sync.patch` now rebases onto the private `fn`.
Shell/Settings use `read_clipboard(ClipboardKind::Standard)` and
`write_clipboard(ClipboardKind::Standard, ...)`; the scroll delta API now takes
the viewport size. Tests that need a repaint use
`run_until_parked_with_frame` and advance synthetic animation clocks in steps.
No production icon/SVG path needed changes.

The 2026-12-22 sync (`6aa42c98`, 85 commits since `a56be14b`) constructs `App`
at launch and scopes application access through context traits, replaces the
cached-entity architecture with frame records, unifies element interactivity
listeners, and adds angle constructors for rotations. `0002-text-rotation.patch`
was rebased onto the new glyph painter and now also sets the transformation on
`SubpixelSprite`; `0007-file-drop-ended.patch` uses the unified
`mouse_listeners` list; `0001`/`0003`/`0004`/`0005` only needed context updates.
GPUI no longer routes Zed's service stack, so `gpui_http_client` dropped
`zed-async-tar`/`xattr`; that removed the reason for the `libc 0.2.189` pin and
the lock moved to `libc 0.2.191` (required by `parking_lot_core 0.10`). The
deprecated `Window::show_character_palette` is now called only on macOS.

The 2026-12-17 sync (`a56be14b`) made `ParsedSvg::intrinsic_size` public and
adjusted SVG atlas geometry limits, but the public `SvgRenderer`/`img()` paths
Clarion uses did not need code changes. The patch set applied unchanged. The
new size accessor is a candidate for exact longest-side icon rasters; the
current `SvgSize::Size` path is sufficient for now.

The 2026-12-16 sync (`7a314005`) rasterizes `img()` SVGs at their painted
size and keeps a parsed SVG on `RenderImage` for later paint-time rasters. The
public `SvgRenderer` API is unchanged, so Clarion's `icons`/Dock path needed no
code change. `0001-glass-region.patch` was rebased onto the new
`set_input_region` documentation, and `0005-external-drag.patch` now names
`crate::ExternalDragPayload` so upstream import churn cannot break it.

The 2026-12-15 sync (`9c4e51b3`) moved the shared element interactivity out of
`elements/div.rs` into `elements/interactivity.rs` and made the window's
interaction state private, so `0002-text-rotation.patch` and
`0007-file-drop-ended.patch` were rebased onto the new layout. Upstream also
renamed `ImageFormat::Png` to `ImageFormat::PNG` (the old name is a deprecated
alias) and replaced `RenderImage::new(image::Frame)` with
`RenderImage::from_frames(ImageFrame)`. Clarion's Shell/Settings now rasterize
theme SVGs through the public `App::svg_renderer()` / `SvgRenderer` instead of
linking their own resvg, and the Dock consumes its `RenderImage` directly
instead of encoding and decoding a PNG. They enable GPUI's `image` feature:
without it `DefaultImageDecoder` is a no-op, so raster images (and the
`resvg/raster-images` support used by icon themes) disappear. The compositor,
which has no GPUI, still links the same `resvg 0.51` directly for Stage Manager
app badges.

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
