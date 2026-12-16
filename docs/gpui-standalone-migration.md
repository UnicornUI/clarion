# Standalone GPUI migration

Status: source migration complete on `feat/gpui-standalone`; shell and settings
compile, all their tests pass. Runtime parity still needs a manual desktop pass,
and a few platform features are tracked below.

## Pin

- Upstream: `https://github.com/zed-industries/gpui`
- Revision: `7a314005faf283a13a0e61eaa1ea6278f0d3036b` (main, 2026-12-16; crates.io latest release is still v0.3.0)
- Not vendored: `scripts/prepare-gpui.py` materializes the upstream snapshot
  into gitignored `.gpui-src/` and applies `third_party/gpui/*.patch`; the workspace
  path-depends on `.gpui-src/crates/{gpui,gpui_platform}`.
- Unmerged changes are one patch per upstream PR candidate. The fork
  `UnicornUI/gpui` is only the PR vehicle and is not a build dependency.
- Linux dispatcher background workers are capped at 8 by
  `0008-cap-dispatcher-workers.patch`, matching the old standalone behavior.
- Record and lifecycle: `docs/gpui-fork.md`.
- The latest main uses the Git `zed-font-kit 0.14.1-zed`
  (`94b0f28166665e8fd2f53ff6d268a14955c82269`); GPUI's screen-capture
  support and its `zed-scap` dependency are gone. The old published-deps
  workaround is still unnecessary.

## API mapping

| old 0.2.2 fork | standalone GPUI |
| --- | --- |
| `Application::new()` | `gpui_platform::application()` |
| `keep_alive` | `App::with_quit_mode(QuitMode::Explicit)` |
| `cx.open_window(...) -> Result` | `App::open_window_sync(...) -> Result` (local addition) |
| `LayerShellOptions { output, margins, exclusive_zone: i32, keep_alive }` | `gpui::layer_shell::LayerShellOptions` + `WindowOptions::display_id`; `exclusive_zone: Option<Pixels>`, `margin: Option<(Pixels, Pixels, Pixels, Pixels)>` |
| `LayerShellAnchor` struct | `gpui::layer_shell::Anchor` bitflags (`Anchor::all()`, `Anchor::TOP \| ...`) |
| `LayerShellLayer` / `LayerShellKeyboardInteractivity` | `gpui::layer_shell::{Layer, KeyboardInteractivity}` |
| `window.set_layer_exclusive_zone(i32)` | `window.set_exclusive_zone(Pixels)` |
| `window.focus(&handle)` | `window.focus(&handle, cx)` |
| `flex_shrink()` | `flex_shrink(1.)` |
| `paint_shadows` | `paint_drop_shadows`; `BoxShadow { inset, .. }` |
| `ScrollWheelEvent` / `on_scroll_wheel` | `ScrollEvent` / `on_scroll` |
| `line.paint(origin, height, window, cx)` | `line.paint(origin, height, TextAlign, Option<Pixels>, window, cx)` |
| `impl IntoElement for ManualElement` | removed; `impl Element` has a blanket `IntoElement` |
| `FileDragIcon` + `window.start_file_drag(paths, icon)` | `ExternalDragPayload::Files(FileDragPaths)` + `window.start_external_drag(...)` |
| `FileDragEndedEvent` on `Window::on_mouse_event` | `FileDropEvent::Ended` via `Element::on_file_drop_ended` |
| `window.with_text_rotation` | ported in the new renderer (glyph `TransformationMatrix`) |

## Testing adaptations

- Layout bounds snap to device pixels now; two Dock assertions allow 1 px of
  rounding.
- The test platform starts with the pointer at `(0, 0)` and GPUI re-evaluates
  hover on every layout change, so Dock hover in tests is driven by simulated
  pointer events only (`cfg!(test)` gate on the root `on_hover`). Real exits
  use `MouseExitEvent`; moving outside the hitbox no longer reaches
  `on_mouse_move`.
- `DesktopView` does not spawn its OS worker thread under `cfg(test)`: a
  background thread scheduling foreground tasks aborts GPUI's deterministic
  test scheduler. The worker itself is still covered by its own unit test.
- GPUI no longer exposes an app-wide decoded-image budget; the old
  `the_decoded_image_cache_stays_under_its_budget` test was removed. Clarion's
  own `image_cache::ByteCache` budget tests remain.

## Remaining gaps

1. **Native drag image.** `start_external_drag` passes no icon surface, so a
   native file drag currently has no ghost image. `file_icons::drag_icon` and
   `surface_drag_icon` are kept (`#[allow(dead_code)]`) for when GPUI grows a
   drag image. This is the main UX regression to resolve.
2. **Manual desktop pass.** Rendering moved from Blade to wgpu, and the Wayland
   layer-shell/frost/exclusive-zone paths now use upstream types. Verify bar,
   Dock, panels, launcher, notifications, and HDR/sRGB output on real hardware.
3. **Blade vendor removed.** Nothing in the tree used `blade-graphics` after the
   GPUI switch; the fork and its `[patch]` entry were deleted. The NVIDIA
   `VK_SUBOPTIMAL_KHR` handling now belongs to wgpu's own swapchain path and
   needs validation on NVIDIA + Wayland.
