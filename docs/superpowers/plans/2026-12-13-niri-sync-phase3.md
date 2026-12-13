# niri 同步 Phase 3 实施计划（视口手势 + 布局测试 harness）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 niri 的手势落点规则（居中吸附、越界限制）移植进 `crates/clarion-core/src/viewport.rs`，并评估布局测试 harness 的上游修正。

**Architecture:** 手势是纯数学（`clarion-core`，可单测）；`src/layout/scrolling.rs` 只是适配层。测试 harness 的改动牵扯 Clarion 自己的新窗口宽度语义，需要单独决策。

**Tech Stack:** Rust 2021、`clarion-core` 纯函数测试、`src/layout/tests.rs` op harness。

**Spec:** `docs/niri-upstream-sync-2026-12-13.md` §5 Phase 3。

## Global Constraints

- 不运行 `cargo fmt`；不引入新 clippy 警告。
- `context.centered`（居中布局）分支保持原样，只改非居中分支。
- 四个上游提交必须一次落地，中间态都是回归。

## Review Focus

- 居中布局（`centered = true`）的落点不能变。
- 列总宽小于工作区时 `leftmost_snap > rightmost_snap` 不能 panic。
- 全屏列、maximized 小固定列仍要能落到正确吸附点。

---

### Task 1: 手势重写（`e1dc654c` + `4980def3` + `f73c1456` + `02ee0585`）

**Files:**
- Modify: `crates/clarion-core/src/viewport.rs`（`snap_gesture` 非居中分支）
- Test: 同文件 `mod tests`

**Interfaces:**
- Consumes: `SnapContext::{working, parent, view_width, gaps, center_on_overflow}`、`Release::{current, target, velocity}`
- Produces: 无签名变化；`snap_gesture` 的落点集合变化。

- [x] **Step 1: 写失败测试** `release_centers_on_the_column_under_the_gesture`
- [x] **Step 2: 跑测试确认失败**（旧实现返回 `to: -430`）
- [x] **Step 3: 实现**：每列总是推入 center 吸附；左右吸附仅在相邻列不 overflow 时推入；记录 `leftmost/rightmost` 与 `current_view_pos`，在释放越过边界时才保留越界吸附
- [x] **Step 4: 加边界测试** `release_keeps_edge_snaps_unless_the_gesture_went_past_them`（未越界夹到 -20，越界可到 -300）
- [x] **Step 5: 跑 `cargo test -p clarion-core` 与 `-p clarion --lib viewport`**

---

### Task 2: 布局 harness 的上游修正（`6d9275d9` + `4cbe17ad`）

**Files:**
- `src/layout/tests.rs`

结论：**对齐 niri**。`6d9275d9` 不是生产语义变更——niri 与 Clarion 的生产路径都先算
`resolve_default_width(rules.default_width, ...)`（Clarion: `src/handlers/xdg_shell.rs:1288`），
只有测试 harness 漏了这一步、把 `None` 直接传给 `add_window`（= 客户端请求宽度）。
`new_window_size(None) → 0` 只是底层兜底，不是新窗口规则。

- [x] harness 的 `Op::AddWindow` / `AddWindowNextTo` 传入解析后的默认宽度
- [x] 给 `preset_column_width_reset_after_set_width` 补上 `default_column_width: None`（与 niri 一致）
- [x] 移植 `preset_column_width_matches_for_new_window`
- [x] `cargo test -p clarion --lib layout::` → 383 passed

### Task 3: `cc35f21f` 的 12 个移动列尺寸测试

- [x] 移植 `Op::SetOutputScale` 与 11 个测试；快照数值与 niri **完全一致**，说明 Clarion 的尺寸数学未偏离
- [ ] `move_workspace_to_output_with_different_size` 未移植：它用「先加窗口、再按 id 设宽」构造两列，
  Clarion 的 harness 会把两次宽度设置落到同一列（两窗口都变 200）。同类的列/输出/缩放变体已覆盖该路径，
  留待 harness 的按窗口宽度语义单独修正。

---

## 验收

```sh
cargo test -p clarion-core
cargo test -p clarion --lib
cargo test --workspace
```
