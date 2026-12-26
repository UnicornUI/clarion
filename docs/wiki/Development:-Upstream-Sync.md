# Upstream sync (niri → Clarion)

This page records the state of the manual upstream sync between Clarion and
[niri](https://github.com/YaLTeR/niri), so the next sync can start from facts
rather than re-discovering the same gaps.

## Current pins

| Item | Value |
| --- | --- |
| Clarion branch | `feat/gpui-standalone` |
| Last full sync record | `feat/gpui-standalone` (2026-12-26) |
| Upstream reference | niri `main` `7ad955d7` (2026-12-24) |
| Shared niri baseline | `87b89442` (2026-12-12, previous sync) |
| Smithay pin | `907cdaa774f9d7d62a2767a4de98bd4c6780df12` (2026-12-22) |
| Smithay local patch | `third_party/smithay/clarion-smithay.patch` |
| Phase plan | `docs/niri-upstream-sync-2026-12-13.md` |

Upstream reference is niri `main` itself. `niri-edge` is retired: its toplevel
capture and minimize branches are upstream or replaced by Clarion's own Shell
minimize, and the fork stopped at `7c0b45e2` (2026-11-11). Clavis stays only as
a historical visual reference.

Clarion's git history was rewritten; niri commit hashes are not ancestors of
Clarion commits. Do **not** try to `git merge` niri directly. Sync is a manual,
code-level port plus this ledger.

## What has already been ported

The following areas were ported and verified in the current branch. Treat them
as done unless new upstream work changes the same code.

### Input and bindings

- Press/release `BoundAction` model, release actions for keys, mouse buttons and
  tablet stylus buttons.
- Pass-through binds, release-only pass-through default, bare modifier / `Mod`
  triggers, press-order-independent modifier-only binds.
- Bind lookup with modified keysym, raw keysym and raw ASCII fallback; XF86 key
  names; NUL-byte key names rejected instead of panicking.
- Hardcoded overview/launcher binds; MRU commit on `ForwardAndHandle`.
- Screenshot UI binds behave like normal binds: modifier-sensitive, no repeat,
  screenshot binds take precedence over configured binds.
- VT switch / power-off hardcoded binds do not repeat; LEDs refresh after keymap
  changes.
- `change-vt` action, GlobalShortcuts `org.gnome.Shell` accelerator methods.
- `InputTime` propagation from keyboard, pointer, scroll, tablet and switch
  events into `do_action`; GNOME activation actions use the real event time.
- `toggle-touchpad` action and `TouchpadToggled` IPC event.
- `touchpad.pinch-sensitivity` + window rule `pinch-sensitivity`.
- Client-managed global hotkeys via `xx-hotkey-v1` (unrestricted clients only; config and
  portal binds shadow them; serials feed xdg-activation). The Shell's Spotlight
  shortcut uses this path.
- `restore-window` action (by id, or most recent on an output's active
  workspace).

### ext-image-copy-capture

- Output, toplevel and pointer-cursor sources; capture sessions, frames, DMABUF
  and SHM buffers.
- `is-window-cast-target`, IPC cast reporting from the second frame, minimized
  window sessions pausing frames and reporting inactive.
- `block-out-from screen-capture` privacy, output transforms, resize/close
  lifecycle and session cleanup.
- Vulkan DMA-BUF constraints using the output's actual renderer; the old
  `with_primary_renderer` GLES-only restriction was removed.

### Window, output and protocol behavior

- Set/unset fullscreen, maximized-to-edges and windowed-fullscreen actions.
- Scrolling layout `tile_pos_in_workspace_view`, including stationary view
  offsets.
- VRR `fullscreen-only` window rule; `fullscreen-backdrop-color`.
- IME popups at full opacity; layer-shell keyboard-focus fix; DnD icon output
  overlap; frame callbacks skipped while monitors are inactive.
- IPC serde defaults for optional action fields.
- a11y disappearance monitor ignores unrelated well-known names.
- `clarion-session` imports the login environment with
  `dbus-update-activation-environment --systemd --all`.

### Smithay

Smithay follows niri and is pinned to `907cdaa7` (2026-12-22). Upstream fixes
that arrived with this pin are in the base: the cursor unbound-memory-write fix,
`DrmLeaseHandler::drm_lease_state` returning `Option`, `libdisplay-info` 0.4,
winit tablet-pad events and the beta.5 winit event loop, in addition to the
earlier server-side key repeat, xdg-decoration v2, SolidColor direct scanout,
selection rebroadcast avoidance, and the layer opposite-anchor fix. `clarion-smithay.patch` is only
Clarion's local work: HDR/color properties staged in the same KMS commit,
deferred-render retry, buffer-age reset without releasing held slots, and
seat-handoff pause/destroy ordering. See `third_party/smithay/README.realand.txt`.

Both `smithay` and `smithay-drm-extras` are now `[patch]`ed to the vendored tree
(`third_party/smithay` and `third_party/smithay/smithay-drm-extras`), so they no
longer resolve from different revs. `scripts/test_vendor_records.py` normalizes
patch paths that point into a multi-crate vendor tree.

Server-side key repeat is driven by `Clarion::key_repeat` (`KeyRepeat<State>`)
with `set_compositor_side_repeat(true)`; the compositor-side bind repeat stays
separate as `bind_repeat_timer`.

Key repeat has two known limits. Smithay's input-method keyboard grab does not
forward compositor-side repeats, so with fcitx5/ibus grabbing the keyboard, a
`wl_keyboard` v10+ client gets the press once and no repeats; older clients keep
client-side repeat. niri ships the same combination, so this is upstream parity,
not a Clarion regression — fixing it would need a ninth local patch. The GPUI
Shell is unaffected because its Wayland client binds `wl_seat` at version 9 and
therefore still repeats client-side; do not raise that cap without teaching
GPUI's `wl_keyboard` handler about compositor-side repeats.

Layer surfaces now follow the upstream sizing rule: a non-zero requested size is
honoured and centred inside an opposite-edge anchor, and only a zero size asks
the compositor to fill the anchored dimension. `tests::layer_shell` was updated
to request `(0, 0)` when it means "fill the output"; every Clarion Shell surface
uses full-output bounds, so the change is identity for the bar, Dock and panels.

## Intentional differences (do not port blindly)

| Area | Clarion | Why |
| --- | --- | --- |
| Minimize / Genie configuration | Driven by the Shell and `SetMinimizeTarget`; no `window-minimize` / `window-minimize-effect` KDL knobs | Clarion's shell owns the minimize presentation and target geometry |
| IPC capabilities | `Capabilities(Vec<String>)` | Clarion exposes capabilities as a string list |
| Animation targets | `SetMinimizeTarget` instead of `SetWindowAnimationTargets` | Same reason as minimize |
| Dynamic cast target | Clarion-specific target naming/management | Existing portal/dynamic-cast design |
| PipeWire SHM fallback / `disable-pipewire-dmabuf` | Not implemented | PipeWire screencast is DMA-BUF-only; ext-image-copy already provides SHM capture. Add a PipeWire SHM path only if a concrete VM/remote/driver requirement appears |

Clarion-only features are not upstream gaps: native Vulkan composition,
HDR/scRGB color management, `clarion-core`, the native Shell/Dock, and the
custom settings/performance tooling.

## Remaining known gaps

1. **`debug { disable-pipewire-dmabuf; }`** — blocked on adding a PipeWire SHM
   screencast path. This is intentionally not a priority unless a real use case
   appears.
2. **`xx-hotkey-v1`** (niri `c438d344`) — ported after the 2026-12-26 round:
   the compositor exposes the experimental global to unrestricted clients only,
   shadows client hotkeys with config/portal binds, and accepts its serials for
   xdg-activation. The GPUI Shell registers its Spotlight trigger
   (`Super+Space`) through `clarion-shell/src/hotkeys.rs`.
3. **Phases 2–7 of the 2026-12-13 plan** — see
   `docs/niri-upstream-sync-2026-12-13.md`. The highest-value open items are the
   viewport gesture rewrite, `offscreen-fps`, XDG `Suspended`, fullscreen layer
   input ordering, `block-out-from kind="hide"`, and the spawnserver.

`InputTime` propagation was completed after the first sync record; it is no
longer a gap.

## How to sync next time

### 1. Update and enumerate the reference

```sh
cd ../niri
git fetch --all --tags
git log --oneline 87b89442..HEAD   # previous sync baseline is in Current pins
```

Record the new reference HEAD in this page before touching code. If upstream
rebased or force-pushed, use the previous reference HEAD as the base and compare
code, not hashes.

### 2. Classify commits

For every commit decide one of:

- **already ported** — point to the Clarion code or commit;
- **missing** — no equivalent code;
- **partial** — some pieces exist;
- **N/A** — docs, CI, tests, platform-specific (OpenBSD, X11 host-env spawn),
  or an intentional Clarion divergence.

Verify in code. Useful places:

- `clarion-config/src/binds.rs`, `clarion-config/src/window_rule.rs`,
  `clarion-config/src/input.rs`, `clarion-config/src/debug.rs`
- `clarion-ipc/src/lib.rs`, `clarion-ipc/src/state.rs`
- `src/input/mod.rs`, `src/compositor.rs`
- `src/handlers/`, `src/protocols/`, `src/layout/`, `src/window/`
- `src/tests/`
- `third_party/smithay/` for Smithay changes

Do not trust commit titles alone: several upstream commits were squashed or
re-implemented in Clarion under different names.

### 3. Port with tests

- Add a failing test first for behavior changes (parser, event stream, input,
  capture, layout).
- Run `cargo test --workspace` before committing.
- Keep one feature per commit; update this ledger in the same branch.
- If the port touches a Clarion-only area (Vulkan, Shell, HDR), write a
  Clarion-specific test rather than copying an upstream test verbatim.

### 4. Update the Smithay pin

If niri moves Smithay:

```sh
# In a checkout of Smithay at the new revision:
git archive <new-rev> | tar x -C third_party/smithay
cd third_party/smithay
git apply clarion-smithay.patch   # or port rejected hunks by hand
```

Then:

1. Update the `Revision:` line in
   `third_party/smithay/README.realand.txt`.
2. Regenerate `clarion-smithay.patch` if hunks changed; verify it applies to a
   pristine checkout of the new revision (`patch -p1` and `git apply --check`).
3. Point **both** `smithay` and `smithay-drm-extras` at the vendored tree in
   `Cargo.toml` (`[patch]` accepts `third_party/smithay/smithay-drm-extras`; the
   audit script normalizes it to the checkout root), then refresh `Cargo.lock`
   with `cargo update -p smithay -p smithay-drm-extras`.
4. Run `python3 -m pytest -q scripts/test_vendor_records.py` — it cross-checks the
   recorded revision against `AGENTS.md`, the patch targets against the tree, and
   the manifest pins against the documentation.
4. Watch for dependency-coupled API changes. The `2923f224 -> 65aa86fa` move
   needed one adaptation: winit beta.4 changed the window-creation error type,
   so `src/backend/winit/native_window.rs` stores it as `String`.
5. Run the full test matrix and a live session check.

### 5. Commit and record

- Commit per area, with the upstream commit hashes in the body when useful.
- Update the **Current pins** and **Remaining known gaps** sections here.
- If a gap is intentionally skipped, record the reason, not just “not ported”.

## Verification checklist

```sh
cargo check --workspace --locked
cargo test --workspace
cargo test -p clarion-config --test schema
rustfmt +nightly --edition 2021 --check <touched files>
```

Smithay local patch sanity check (from the vendored tree):

```sh
cd third_party/smithay
cargo test --lib --no-default-features rectangle_subtract_rects_many_checks_all_rects
```

Live session smoke checks:

```sh
clarion --version
clarion msg version
wayland-info | grep -E 'ext_image_copy_capture|image_capture_source_manager'
clarion msg casts
wl-mirror -b extcopy-dmabuf <output>
wl-mirror -b extcopy-shm <output>
```

Also verify: `restore-window`, `toggle-touchpad` + event stream, pinch
sensitivity, screenshots, wlr-screencopy/PipeWire casts, HDR/fullscreen toggle,
VT switch and lock/unlock.

## Merge reflection (mandatory)

Every sync round ends with the three questions in
`docs/niri-upstream-sync-2026-12-13.md` §11 (design philosophy, migration fit,
coverage of Clarion's own features + optimisation opportunities), and the answers
are written back there before the next round starts. A round is not "done" until
that section is updated.

## Ledger

| Date | Reference | Smithay | Branch HEAD | Notes |
| --- | --- | --- | --- | --- |
| 2026-12-26 | niri `7ad955d7` | `907cdaa7` | `feat/gpui-standalone` | 31 upstream commits classified. Smithay vendor bump (winit beta.5, libdisplay-info 0.4, glam 0.34, cursor unbound-write fix, `drm_lease_state -> Option`, `lock_destroyed`), unmap-snapshot clear on mapped subsurface commits, GlobalShortcuts keyboard-only filter, absolute `XDG_RUNTIME_DIR`, `-restricted` Wayland socket, screenshot `send-notification`, `focus-panel-next/previous`, `wp_pointer_warp_v1`, periodic renderer cache sweep, empty-workspace view offset. `xx-hotkey-v1` ported and the Shell registers Spotlight (Super+Space) through it. |
| 2026-12-14 | niri `87b89442` | `2bfaac35` | `feat/gpui-standalone` | Phases 1–7 ported (46 commits, fast-forwarded from the temporary `upstream/smithay-2bfaac35` branch): Smithay vendor bump, key repeat, 9 behaviour fixes, gesture rewrite, action/config surface, lock-screen/IME, `block-out-from hide`, `drm-lease`, spawnserver. 86 upstream commits classified; live smoke recorded in `docs/niri-upstream-sync-2026-12-13.md` §10. |
| 2026-11-17 | niri-edge `7c0b45e2` | `65aa86fa` | `f61c759` | 105 upstream commits classified; ext-image-copy, input/binds, InputTime, a11y, touchpad, pinch, restore-window and Smithay pin done. Only `disable-pipewire-dmabuf` remains intentionally open. |
