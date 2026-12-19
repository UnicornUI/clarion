# Task 8 report

## Implementation
- Added an opaque-black fill pixel regression test for ScreenCapture privacy.
- Added `OutputState.refresh_at` in the shared unadjusted clock domain.
- Open rails (or active workspace swaps) arm a single refresh deadline; due deadlines request a redraw through `are_animations_ongoing_on`, and `advance_animations` advances the deadline by `texture_interval_ms`.
- Removed the obsolete `StageRailPlan.refresh_textures` field and construction.

## Files
- `src/ui/stage_manager/mod.rs`
- `src/tests/stage_manager_render.rs`

## TDD evidence
- RED: the pulse test failed before implementation because no refresh deadline existed. The fill assertion passed RED-stage execution because Task 6's Fill renderer was already implemented; this task therefore required no Fill-path change.
- GREEN: focused pulse test, `stage_manager_render`, and `stage_manager` all pass after implementation.

## Pulse state machine
- `plan_workspaces` arms `refresh_at = now + interval` once while `reveal > 0.01` or a workspace swap is active.
- Closed/inactive rails clear the deadline.
- `are_animations_ongoing_on` returns true only when the deadline is due, in addition to existing animation checks.
- `advance_animations` moves a due deadline forward exactly one interval, avoiding continuous re-arming.

## Tests
- `cargo test -p clarion --lib stage_manager_render`: 24 passed.
- `cargo test -p clarion --lib stage_manager`: 60 passed.
- Output contains only the existing `src/tests/privacy.rs` `noop_method_call` warning.

## Self-review
- Diff is limited to the requested compositor module and render test files; no formatting or unrelated changes.
- Commit: `96184e8 feat(stage-manager): keep live rail thumbnails private and fresh`.
- No concerns beyond the known baseline warning.

## Review fixup
- Moved refresh deadline arming/clearing from `pointer_moved` into `plan_workspaces`, after reveal animation state is advanced.
- Opening detection now includes reveal progress, reveal animation, target, and workspace swaps; closing clears only after those states are inactive.
- The pulse test now covers initial open, due pulse, immediate suppression after advance, second interval pulse, and closed-rail suppression over a long interval.
- `advance_animations` schedules the next deadline from the current clock (`now + interval`) so a delayed frame emits one pulse rather than replaying missed intervals.

Validation: `stage_manager_render` 24 passed; `stage_manager` 60 passed; only the known privacy noop warning remains.
