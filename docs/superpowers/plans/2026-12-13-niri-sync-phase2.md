# niri 同步 Phase 2 实施计划（零依赖行为修复 + 全屏 layer 语义）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 移植 niri `7f81a7f7..87b89442` 中不依赖 Smithay 升级的 9 个行为修复（尺寸覆盖规则、layer 清理、watcher、光标、隐式重绘、全屏 layer 输入/焦点、触控激活、tty 异常状态）。

**Architecture:** 全部是合成器侧的小范围修改，逐文件对齐 niri 语义；不新增配置键，不改 IPC。

**Tech Stack:** Rust 2021、Smithay `2bfaac35`、`src/tests` fixture。

**Spec:** `docs/niri-upstream-sync-2026-12-13.md` §0 原则、§5 Phase 2。

## Global Constraints

- 不运行 `cargo fmt`；不引入新 clippy 警告。
- 每个任务一个提交，提交前 `cargo test -p clarion --lib` 相关测试必须绿。
- 行为类改动必须先写失败测试；纯记录/清理类允许直接改并跑受影响测试。
- 不改配置默认值、不加新 KDL 键。

## Review Focus

- 全屏窗口下的输入：点击/键盘焦点不能落到被全屏挡住的 layer 上。
- Popup grab：被挡住的下层 layer 不能抢键盘 grab，且不能误伤 overlay。
- 尺寸规则：全屏/最大化仍要遵守 min/max 规则，且不能影响普通平铺窗口。
- 光标：启动时的居中不能被“已在目标输出”短路掉。
- 设备/输出消失：任何映射表都不能留下悬空项。

---

### Task 1: 尺寸覆盖规则作用于最大化/全屏（`ef54ab54` + `bb2ef5ce`）

**Files:**
- Modify: `src/layout/tile.rs:1272-1300`
- Modify: `src/layout/workspace.rs:1557-1600`（`configure_new_window` 的 Fullscreen/Maximized 分支）
- Test: `src/tests/fullscreen.rs`

**Interfaces:**
- Consumes: `ResolvedWindowRules::{apply_min_size, apply_max_size}`（`src/window/mod.rs:348,361`）
- Produces: 无新 API。

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn fullscreen_honours_max_size_rule() {
    let config =
        clarion_config::Config::parse_mem("window-rule { max-width 500; max-height 700; }").unwrap();
    let mut f = Fixture::with_config(config);
    f.add_output(1, (1920, 1080));
    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    f.client(id).window(&surface).ack_last_and_commit();
    f.double_roundtrip(id);

    let window_id = f.clarion().layout.windows().next().unwrap().1.window.clone();
    f.clarion().layout.set_fullscreen(&window_id, true);
    f.double_roundtrip(id);

    let (_, configure) = f
        .client(id)
        .window(&surface)
        .recent_configures()
        .last()
        .unwrap();
    assert_eq!(configure.size, (500, 700));
}
```

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib fullscreen_honours_max_size_rule`
Expected: FAIL，configure size 是输出尺寸而不是 500×700。

- [ ] **Step 3: 实现**

`src/layout/tile.rs` 两处：

```rust
        let size = size.to_i32_round();
        let rules = self.window.rules();
        let size = rules.apply_max_size(size);
        let size = rules.apply_min_size(size);

        self.window
            .request_size(size, SizingMode::Maximized, animate, transaction);
```

`request_fullscreen` 同理（`self.view_size.to_i32_round()` 后套规则）。
`src/layout/workspace.rs` 的 Fullscreen/Maximized 分支对 `self.view_size` / `self.working_area.size`
先 `to_i32_round()`，再 `apply_max_size`、`apply_min_size`，最后写入 `state.size`。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib fullscreen` 与 `--lib layout::`
Expected: 新测试通过，原有 fullscreen 快照不变（普通平铺路径未动）。

---

### Task 2: 输出消失后清理已销毁的 layer 表项（`cdd93aa1`）

**Files:**
- Modify: `src/handlers/layer_shell.rs:56-76`
- Test: `src/tests/remove_output.rs`

- [ ] **Step 1: 写失败测试**

在 `src/tests/remove_output.rs` 增加：在 `headless-2` 上建 layer → `f.clarion().remove_output(&output)` →
`panel.layer_surface.destroy()` + roundtrip → 断言
`assert!(f.clarion().mapped_layer_surfaces.is_empty())`。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib layer_surface_destroyed_after_output_removal`
Expected: FAIL（`mapped_layer_surfaces` 仍有一条）。

- [ ] **Step 3: 实现**

`layer_destroyed` 的 `else` 分支加入：

```rust
            // The output may already be gone; drop any stale entry by surface.
            self.clarion
                .mapped_layer_surfaces
                .retain(|layer, _| layer.layer_surface() != &surface);
```

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib layer_surface_destroyed_after_output_removal`，再跑
`cargo test -p clarion --lib layer_shell`。

---

### Task 3: 配置文件消失时失效缓存属性（`310929eb`）

**Files:**
- Modify: `src/utils/watcher.rs::WatcherInner::check`
- Test: `src/utils/watcher.rs::tests`

- [ ] **Step 1: 写失败测试**

仿照现有 `recreate_file`（`src/utils/watcher.rs:572`）：写入用户配置 → 移走到同目录另一个名字 →
`assert_unchanged` → 移回原名 → `assert_changed_to("a")`。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib recreate_file_with_same_props`
Expected: FAIL（移回后没有 change）。

- [ ] **Step 3: 实现**

`check()` 的 `else` 分支返回前加 `self.last_props = None;`。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib watcher`.

---

### Task 4: 光标已在目标输出时不 warp（`b116e1af`）

**Files:**
- Modify: `src/compositor.rs:1289`
- Test: `src/tests/pointer_outputs.rs`

- [ ] **Step 1: 写失败测试**

两个输出 1920×1080 并排；把光标放到 output 2 中央 → `focus_output(2)` →
断言指针位置未变（仍是指针原坐标，而不是 output 2 中央）。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib focusing_the_output_under_the_cursor_keeps_the_pointer`
Expected: FAIL（指针被移到中央）。

- [ ] **Step 3: 实现**

```rust
    /// Moves the cursor to the center of the output, unless it's already on that output.
    pub fn move_cursor_to_output(&mut self, output: &Output) {
        if self.clarion.output_under_cursor().as_ref() == Some(output) {
            return;
        }
        let geo = self.clarion.global_space.output_geometry(output).unwrap();
        self.move_cursor(center(geo).to_f64());
    }
```

启动路径（`focus_output` 初始化）仍无条件居中，保持原行为。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib pointer_outputs`。

---

### Task 5: 显示器类动作补隐式重绘（`85f313e9`）

**Files:**
- Modify: `src/input/mod.rs`（`FocusMonitor*` / `Move*ToMonitor*` 分支）

- [ ] **Step 1: 实现（先加断言测试不现实：重绘队列无公开计数）**

先把测试写为“现有行为不变”：跑 `cargo test -p clarion --lib pointer_outputs` 记录基线。

- [ ] **Step 2: 在分支末尾补 `queue_redraw_all()`**

每个 `FocusMonitor*` / `Move*ToMonitor*` 分支在完成焦点/移动后调用
`self.clarion.queue_redraw_all();`（与相邻动作一致）。

- [ ] **Step 3: 跑测试**

Run: `cargo test -p clarion --lib mode_transitions pointer_outputs`。

---

### Task 6: 全屏下的遮挡判断（`9f68e34f`）+ 触控激活（`b888f40f`）

**Files:**
- Modify: `src/compositor.rs:4155`（`is_layout_obscured_under`）
- Modify: `src/handlers/mod.rs:847`（`XdgActivationHandler::token_is_valid`）
- Test: `src/tests/fullscreen.rs`、`src/tests/layer_shell.rs`

- [ ] **Step 1: 写失败测试**

a) 全屏窗口 + Top layer 上的 popup：`is_layout_obscured_under` 必须为 false（全屏在 top layer 之上）。
b) 触控：模拟 touch down 后用一个更新的 serial 调 `token_is_valid`，应为 true。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib fullscreen_layer_popup_not_obscured`

- [ ] **Step 3: 实现**

`is_layout_obscured_under` 在进入 layer 检查前：

```rust
        let Some(mon) = self.layout.monitor_for_output(output) else {
            return false;
        };

        // A fullscreen window above the top layer covers bottom and background popups.
        if mon.render_above_top_layer() {
            return false;
        }
```

`token_is_valid` 增加触控分支：

```rust
        // Touch has no enter event, so check against the last touch down instead.
        let touch_last_down = seat.get_touch().and_then(|touch| touch.last_down());
        if touch_last_down.is_some_and(|last_down| serial.is_no_older_than(&last_down)) {
            return true;
        }
```

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib fullscreen layer_shell touch`.

---

### Task 7: 全屏下拒绝下层 layer 的 popup grab（`244951c4`）

**Files:**
- Modify: `src/handlers/xdg_shell.rs::grab`（layer root 分支）
- Test: `src/tests/layer_shell.rs`

- [ ] **Step 1: 写失败测试**

全屏窗口 + Top layer 上带 popup 的 layer：popup grab 必须被拒绝（popup 被 dismiss，键盘焦点留在全屏窗口）。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib popup_grab_below_fullscreen_is_denied`

- [ ] **Step 3: 实现**

在现有 layer grab 校验之后：

```rust
                let mon = self.clarion.layout.monitor_for_output(output).unwrap();
                if mon.render_above_top_layer() && layer.layer() != Layer::Overlay {
                    trace!("ignoring popup grab for a layer surface below fullscreen window");
                    let _ = PopupManager::dismiss_popup(&root, &popup);
                    return;
                }
```

（若 `layer` 闭包未暴露 `Layer`，从 `layer.layer_surface().cached_state().layer` 取。）

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib layer_shell fullscreen`。

---

### Task 8: 全屏下跳过非 background layer（`f7f59fb9`，按 Clarion 实现）

**Files:**
- Modify: `src/compositor.rs` 的焦点顺序与 `contents_under`
- Modify: `src/scene/mod.rs` / `crates/clarion-scene/src/lib.rs`（仅当测试显示视觉不一致）
- Test: `src/tests/fullscreen.rs`、`src/tests/layer_shell.rs`

- [ ] **Step 1: 写测试**

全屏 + Top/Bottom layer：键盘焦点必须落在全屏窗口；`contents_under` 在窗口区域不能返回被挡住的
Top/Bottom layer 表面（Background 仍可见）。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib fullscreen_keeps_focus_and_hit_testing_layer_above`

- [ ] **Step 3: 实现**

按 niri：`render_above_top_layer()` 时焦点顺序是 Overlay → layout → Background（跳过 Top/Bottom），
`contents_under` 同样跳过 Top/Bottom 的 popup/toplevel（保留 Background）。
Clarion 的 `ScenePlan` 若已把这些层排在窗口之后，则不改编排，只改输入/命中。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib fullscreen layer_shell spread_input`。

---

### Task 9: tty 异常重绘状态不崩溃（`d298b16b`）

**Files:**
- Modify: `src/backend/tty.rs`（`RedrawState` 匹配处）
- Test: 现有 `src/tests/frame_scheduling.rs` / `winit_frame_callbacks.rs`

- [ ] **Step 1: 定位 Clarion 的等价状态机**

Clarion 的重绘状态在 `src/output_schedule.rs` / `src/backend/tty.rs`；先 `rg "WaitingForEstimatedVBlank"`
找到等价 `unreachable!()`，确认哪些是“预期之外但不必崩溃”。

- [ ] **Step 2: 改 `unreachable!()` 为记录错误并继续**

保留清理残留 timer 的逻辑（若该状态持有 token，`event_loop.remove(token)`）。

- [ ] **Step 3: 跑测试**

Run: `cargo test -p clarion --lib frame_scheduling winit_frame_callbacks`。

---

## 验收

```sh
cargo test -p clarion --lib
cargo test --workspace
```

每任务一个提交；分支 `upstream/smithay-2bfaac35`（已合并到 `feat/gpui-standalone`）。
