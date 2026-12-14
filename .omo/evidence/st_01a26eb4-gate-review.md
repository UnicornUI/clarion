# Gate review — workspace rail / workspace switch animation / Dock polish

- Task: `st_01a26eb4` (parent `01a23ef7-55c6-7d77-b5cf-fe276bb7545d`)
- Repo/branch: `/home/unicorn/codelib/RustCode/clarion` @ `feat/gpui-standalone`
- Reviewed revision: **HEAD `95d03fa`** (change set `3329f99..95d03fa`)
- Input snapshot: `/tmp/clarion-uncommitted.diff`
  (sha256 `28f80f4eb99c5701ec0ab8fb91786fea5cfc35aa6b18c9256ec884933ad0a540`)
- **Artifact drift:** the worktree was committed/re-written while this review ran. At review start HEAD was `995d980` with the 32-file uncommitted diff above; at review end HEAD is `95d03fa` (rebased + follow-ups `2e47cdc`, `21bf1f8`, `95d03fa`) and the tree is clean. The snapshot no longer equals `git diff` against the new base. Every finding below was re-verified against the **HEAD file contents** (line numbers are HEAD line numbers), not only against the snapshot.

## Recommendation: **REJECT**

The core rail/switch design is coherent and the main happy paths are covered by tests,
but the change set still contains (a) a no-op compatibility config field that is
advertised through the public editor schema and "guarded" by unreachable test branches,
(b) a user-visible drag regression outside the Stage Manager scope, (c) a snap in the
"cancel" half of the new drag-scale animation, and (d) a test that tautologically
"covers" the workspace-mode-preservation criterion without ever setting a non-default
mode. These are concrete and fixable without redesign.

---

## Blockers

### B1 — No-op `windows` compatibility field leaks into the public config schema; its tests are unreachable
- **violatedCriterion:** G5 repo rule — "no unnecessary abstractions or compatibility code without a runtime reason"; G5 "docs/config schema must stay in sync"; G6 "no test that only mirrors implementation".
- **evidencePointer:**
  - `crates/clarion-config/src/misc.rs:159-176` — `StageManagerWindows` + `StageManagerPart.windows: Option<StageManagerWindows>`; comment says it "has no runtime meaning" and `MergeWith` ignores it.
  - `crates/clarion-config/tests/schema.rs:77-81` — `StageManagerWindows`/`::All`/`::One` added to `ADDED_OVERVIEW_TYPES` (i.e. the public editor catalog).
  - `crates/clarion-config/tests/schema.rs:437` and `:462` — the two new `else if actual...StageManagerPart / StageManager` branches.
  - `crates/clarion-config/tests/schema.rs:145-156` — the loop's `actual` list excludes every name in `ADDED_OVERVIEW_TYPES`, so **both new branches can never execute**.
  - `crates/clarion-config/schema_codegen.rs:309-313` — only structs with `knuffel`-attributed fields are emitted, so a `StageManager` (merged runtime) spec does not exist at all; the `:462` branch is doubly dead.
  - History check: `git log --all -S StageManagerWindows` and `-S 'stage_manager_windows'` show the field was never part of any committed config (the only hits are this work). The "former window-set rail" configs this claims to protect have never shipped.
- **Observation:** the schema advertises an editable `windows` choice with no runtime meaning, and the test added to pin that contract asserts nothing (unreachable branch). This is dead code plus false confidence.
- **Fix:** delete `StageManagerWindows`, `StageManagerPart.windows`, the `ADDED_OVERVIEW_TYPES` additions, and both new schema branches. If a real legacy config file actually contains `windows`, document that file and assert the *Part* spec in a branch that is reachable (e.g. compare `schema::spec(\"misc\", \"StageManagerPart\")` directly).

### B2 — Drag preview shrink is unconditional: every window drag shrinks to ~8–40 % of the output height, even with Stage Manager off
- **violatedCriterion:** G3 "Keep drag/release and workspace-drop interactions coherent"; the brief scopes the drag preview to workspace-rail drops; G5 docs/schema sync (no wiki/AGENTS text describes a global drag preview).
- **evidencePointer:**
  - `src/layout/mod.rs:5252-5277` — `preview_scale = (output_height * STAGE_PREVIEW_HEIGHT_FRACTION / window_height).clamp(0.08, 0.40)` and `drag_scale: Animation::ease(1., preview_scale, …)` are created for **every** `InteractiveMoveState::Moving`; there is no `stage_manager_is_on()` / rail-visibility gate.
  - `src/layout/scene_source.rs:437` — `zoom = self.interactive_move_zoom() * moving.drag_scale()` applies it to every moved window's render.
  - `src/ui/stage_manager/mod.rs` has no test for `drag_scale`; the only rail-drop test (`src/layout/tests/stage_manager.rs:150-217`) calls `move_interactive_window_to_workspace` directly and never exercises a drag.
- **Observation:** on a 1080p output a 700 px-tall window renders ~108 px tall while dragged (~11 % of screen height), including a plain desktop drag with the rail unreachable. The docs (`docs/wiki/Clarion-Features.md` Stage Manager section) describe only dragging onto rail cards.
- **Fix:** default `preview_scale` to `1.0` unless `layout.stage_manager_is_on()` (or the rail is within its reveal distance) — the rail drop is the case that needs the preview. If the shrink is deliberately global, document it in the wiki/AGENTS and add a test for both gated and ungated drags.

### B3 — "Smooth drag scale restore" snaps on the non-release cancel path
- **violatedCriterion:** G3 "smooth drag scale restore".
- **evidencePointer:** `src/input/move_grab.rs:148-160` — `let animated = self.released && …interactive_move_finish_animated(…)`; when the grab is unset without a release (e.g. `on_frame` returns false → `frame()` unsets the grab at `move_grab.rs:455-467`, window death, `on_toggle_floating` failure) the `else` branch calls `interactive_move_cancel` immediately.
- **Observation:** `interactive_move_end` animates alpha back but the tile is re-inserted at full size in the same frame, so a cancel visibly snaps from the ~10 % preview to full size. `Layout::interactive_move_finish_animated(window, cancel)` already supports `cancel = true` (layout/mod.rs:5406-5423), so the API is there.
- **Fix:** attempt the animated restore for non-release cancels too when the drag scale is below 1 (`finish_animated(window, true)`), falling back to the immediate cancel when animations are off.

### B4 — The workspace-mode-preservation test is tautological and does not verify the stated criterion
- **violatedCriterion:** G1 "click switches workspace while preserving that workspace's scrolling/Dwindle/floating mode, window positions and focus"; G6 "test that only mirrors implementation".
- **evidencePointer:** `src/layout/tests/stage_manager.rs:70-125` — `other_mode` (line 94-98) is read from the **currently active** workspace (the source), no `SwitchTilingMode`/`Dwindle` or floating state is ever applied to the target, and the final assert compares the *source* workspace's mode with itself after a round trip. Window positions and focus are never asserted.
- **Observation:** both workspaces are `Scrolling` by default, so the test passes for any implementation that does not touch modes at all; it cannot catch the regression the criterion names.
- **Fix:** set the target workspace to `Dwindle` (and/or float a window) before switching, capture its tile render positions and focused window, switch away and back, then assert mode, positions and focus are unchanged.

### B5 — Formatting-only churn committed against the "no cargo fmt" rule
- **violatedCriterion:** G5 repo rule "不运行 cargo fmt（仓库有自己的 rustfmt.toml，格式化会让 diff 失控）".
- **evidencePointer:** commit `21bf1f8 "style(settings-core): normalize common settings formatting"` — 149 changed lines in `crates/clarion-settings-core/src/common_settings.rs` with **zero behavior change** (every hunk reflows existing code; `git diff -w` of that commit is empty). The same unrelated reflow appears in `src/input/mod.rs`, `src/layout/monitor.rs`, `src/ui/stage_manager/rail.rs` and test files in the change set.
- **Observation:** this is precisely the failure mode the rule warns about (a large diff that hides real changes). It is isolated as a "style" commit, but the brief says the repo rules are part of the success criteria.
- **Fix:** revert the formatting-only hunks (keeping the functional hunks), or record explicit user authorization for the normalization if the parent session asked for it — in which case this blocker drops out.

---

## Notes (in-scope slop / dead code, not blockers by themselves)

1. **Dead tuning knobs:** `StageRailTuning::flip_ms`, `collect_ms`, `restore_ms` (`src/ui/stage_manager/rail.rs:42,45,47,86,88,89`) have no readers anywhere; their docs still describe the removed flip/collect/restore animations.
2. **Dead public rail API:** `stage_manager_click`, `stage_manager_click_with_modifiers`, `card_at`, `card_rect` are now test-only wrappers/aliases of `stage_manager_press` / `workspace_at` (`src/compositor.rs:5488-5500`, `src/ui/stage_manager/mod.rs:695-758`). Only tests call them.
3. **Unused `instant` plumbing:** `StageManagerUi::plan` takes an `instant` argument that `plan_workspaces` ignores (`_instant`, `src/ui/stage_manager/mod.rs:806-830`), while `src/compositor.rs:5535-5539` still computes `config.borrow().animations.off` for it. `self.instant` (set at construction) is the one actually used, and it is not refreshed on config reload.
4. **Vestigial arrangement policy:** `Arrangement` is now a single-variant enum and `WindowPolicy::{collects_hidden_windows, hidden_rects_consume_input, desktop_accepts_input}` return constants (`src/layout/presentation.rs:14-44`). `collects_hidden_windows` has no production caller; `hidden_window_blocks_input` is therefore permanently false. Acceptable as a follow-up cleanup, but it is abstraction with no remaining behavior.
5. **Stale doc comments:** `src/compositor.rs:5378-5381` still says "The clicked window takes the stage, the previous stage window is folded into the rail…"; `src/input/mod.rs:4287` still says "Stage Manager rail cards select a window…". Both describe the removed window-set rail.
6. **Test-only constant mirrors:** the rebased-in Dock tests assert literal delays/glyphs (`the_preview_waits_for_the_prefetch_lead`, `the_folder_collapse_chevron_follows_the_dock_edge`); they cannot fail for any reasonable change to behavior. Harmless but low-value.
7. **Minor code-quality observations:** `stage_manager_workspaces` does an O(n²) `windows.iter().find` per card; `AppIconCache` negative-caches non-RGBA PNG icons forever (Rgb/Indexed icons silently render no badge); `plan` still prunes the global texture vec per-output (re-renders other outputs' cards). None is a correctness failure on its own.

## Missing tests tied to named criteria

- No test exercises the drag **preview shrink or its restore** (`drag_scale`), normal-release or cancel; only the direct layout helper is tested.
- No test covers `WallpaperSurface::ready()` going false during a transition and true only after all outputs commit a non-transition frame (the Dock startup gate), nor the "no post-entrance full-screen redraw" reduced-motion ordering in `Host`.
- No test covers the new card texture cache keys (`rendered_members`, `rendered_drop_target`) in `src/ui/stage_manager/render.rs`.
- No test covers `AppIconCache` theme invalidation or `rasterize_icon`.

## Checked artifacts

- `/tmp/clarion-uncommitted.diff` (full, 7 747 lines, read end to end; matches the old worktree sha above).
- `git diff 3329f99..HEAD` / `git diff ece01d1..HEAD` (final committed change set; 34 → 52 files depending on base), `git show 2e47cdc`, `git show 95d03fa`.
- `src/ui/stage_manager/{mod.rs,rail.rs,render.rs,tests.rs}` (full current files).
- `src/layout/{mod.rs,presentation.rs,scene_source.rs,monitor.rs,tests/stage_manager.rs}` (changed regions + surrounding code; `interactive_move_begin/update/end/cancel`, drag scale, texture cache).
- `src/compositor.rs` (rail press/flight/pointer paths, render scene plan, texture pruning).
- `src/input/{mod.rs,move_grab.rs}` (press consumption, grab release/cancel paths, drop target).
- `clarion-shell/{app.rs,app/panels.rs,dock_motion.rs,view.rs,wallpaper_surface.rs}` (Dock padding, popup geometry, startup gating, readiness).
- `crates/clarion-config/{src/misc.rs,src/schema.rs,schema_codegen.rs,tests/schema.rs,tests/fixtures/schema-v1.rs}`.
- `crates/clarion-settings-core/src/common_settings.rs` and `clarion-settings/src/app.rs` (dropdown mapping; verified `off/workspace/cube` maps to `workspace_switch.0.off` and `workspace_switch.1.off` consistently with `stage_manager_uses_workspace_flight`).
- `docs/wiki/{Clarion-Features.md,Configuration:-Miscellaneous.md,Overview.md}`, `AGENTS.md`.
- `rules/` equivalent: `rustfmt.toml`, `AGENTS.md` (repo rules).

## Evidence gaps

- No ulw-loop plan exists for this session (`agentToolkit.status()` → `ULW_LOOP_PLAN_MISSING`); the report uses the fallback path. No `currentAttemptDir`, no executor code-review report, no manual QA matrix and no notepad path existed in the workspace, so those referenced inputs could not be inspected.
- I did not obtain a completed test run: `cargo test --locked -p clarion --lib` was started in the background and was interrupted when the session stopped; the user states the full workspace tests pass. Consequently "tests pass" is accepted as a user claim, not reproduced here. No test result is used to justify approval.
- The change set was rewritten under review (HEAD `995d980` → `95d03fa`), so the supplied diff is stale relative to HEAD. All blocker line numbers were re-verified in the HEAD tree.
- No GPU/manual run was possible from this gate; the visual flight curves, icon placement and Dock popup rendering are reviewed from code and tests only.
