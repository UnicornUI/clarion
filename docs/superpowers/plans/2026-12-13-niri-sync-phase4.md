# niri 同步 Phase 4 实施计划（配置 / IPC / 动作面）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 niri 的动作参数、`focus-window-previous` 过滤、新工作区动作、FFM 与电源键行为移植到 Clarion 的 config/IPC/input 三层。

**Architecture:** 每个动作都要同时改 `crates/clarion-config`（KDL + `From<clarion_ipc::Action>`）、`crates/clarion-ipc`（serde/clap 字段）、`src/input/mod.rs`（分发）与 shell 里构造该变体的地方。

**Tech Stack:** knuffel（KDL）、serde/clap（IPC）、`src/layout` 动作层。

**Spec:** `docs/niri-upstream-sync-2026-12-13.md` §5 Phase 4。

## Global Constraints

- IPC 新字段必须有 serde 默认值与 clap 默认值，保持旧 JSON/命令行兼容。
- 新增 KDL 字段必须同时更新 `crates/clarion-config/tests/schema.rs` 的契约白名单。
- 每个动作一个提交；`clarion-config`、`clarion-ipc`、`clarion --lib` 相关测试都要绿。

## Review Focus

- 旧配置/旧 IPC 请求在缺省字段时行为不变。
- Shell（Spotlight 等）构造结构体变体处必须同步编译。
- 新工作区动作必须走 `with_desktop_transition`，否则 core 镜像不同步。

---

### Task 1: 多 `open-on-output`（`d2b35c84`）— 已完成（`a17a370`）

### Task 2: `grab-mouse-when-focused`（`531038d8`）— 已完成（`c2729eb`）

### Task 3: FFM `outputs-only`（`541d1389`）— 已完成

`FocusFollowsMouse` 增加 `outputs_only: Option<bool>`；合成器在切换输出后立即返回，不再聚焦指针下
的窗口/图层（该输出自身的活动窗口随输出选择接管焦点，与 niri 的 `active_monitor_idx` 语义一致）。
测试：`src/tests/focus_follows_mouse.rs` 两个用例——outputs-only 时切到输出 2 但焦点停在输出 2 原本的
活动窗口，关闭时聚焦指针下的窗口；config 解析覆盖 `outputs-only=true`/`max-scroll-amount`。

早期「阻塞」的判断基于错误预期（以为窗口焦点应完全不变）；实现后确认 Clarion 与 niri 行为一致。

配置字段与早退实现后测试暴露：`Layout::focus_output` 会通过 core 的 `select_output` 触发桌面过渡，
把活动窗口切到新输出上的窗口；而 `activate_window` 又会把 selected output 切回窗口所在输出。
Clarion 目前没有「只切输出、不动窗口焦点」的 core 原语，因此该规则无法按 niri 语义落地。

- [ ] 先在 `clarion-core` 增加 select-output-without-window-focus 动作，再接 config 字段

### Task 4: 工作区切换 `skip-animation`（`17111dbd`）— 已完成

`focus-workspace-down` / `focus-workspace-up` / `focus-workspace <ref>` / `focus-workspace-previous`
都接受 `skip-animation=true`；IPC 同名可选布尔字段（缺省 false），config 用 knuffel property，
`Monitor::activate_workspace_maybe_animated` 以 `Animation { off: true, .. }` 跳过切换动画。
行为测试 `instant_workspace_switch_does_not_start_an_animation`：即时切换一次 advance 即清除
`workspace_switch` 并落在目标索引；动画路径仍从旧位置起步。

### Task 5: 工作区内移动 `--focus`（`a855fd51`）— 已完成

`move-column-left/right`、`move-column-to-first/last/index`、`move-window-up/down`、`swap-window-left/right`
接受 `focus=false`：列移动不再调用 `order.move_active_to`，改用 `ColumnOrder::move_active_to_keep_index`
（列 id 重新排序但 active 索引不变），窗口移动把 `focus` 传给 `ColumnPolicy::swap`，交换后原索引的
tile 保持不透明。`focus=true`（默认）行为不变。Clarion 自己的浮动层与 BSP dwindle 模式忽略该标志
（与 niri 对浮动层一致），滚动/dwindle 列内仍完整支持。

### Task 6: `focus-window-previous` scope/filter（`fd6b7ed1`）— 已完成（`df41af1`）

IPC 新增可 serde/clap 的 `RecentWindowsScope`/`RecentWindowsFilter`；config 复用 `MruScope`/`MruFilter`；
input 按 scope/filter 过滤候选窗口。

### Task 7: 移窗/列到新工作区（`c89265c7` + `4d768b78` + `2fbc6f3b`）— 已完成

`Monitor::add_or_reuse_empty_workspace_at` 抽出「顶部/底部空工作区复用」逻辑，插入路径也改用它；
`Layout::add_workspace_for_move` + `move_to_new_workspace` / `move_column_to_new_workspace`
在参考工作区上下插入空工作区并移动焦点窗口/列（`focus=false` 时用 `ActivateWindow::No`）。
四个新动作 `move-window-to-new-workspace-below/above`、`move-column-to-new-workspace-below/above`
带可选 reference 与 `focus` 属性；跨输出时走 `move_to_output` / `move_column_to_output`。
测试覆盖 below/above × focus、底部空工作区复用、列移动；config 解析测试覆盖 reference/focus。

### Task 8: 忽略唤醒电源键（`04e36733`）— 已完成（`4fe5b76`）

内部 `PowerKeySuspend` 动作；logind `PrepareForSleep` 在睡眠期间与唤醒后 3 秒内忽略电源键。

### Task 9: FFM 手写板支持（`a3550fa0` + `cd7e90e3`）— 已完成（`404831d`）

`handle_focus_follows_mouse` 接收显式 previous location，平板 motion / proximity-in 调用它。

### Task 10: hotkey overlay 参数化绑定（`f4f80681` + `756af421`）— 已完成

`bind_triggers`（press 或 release）与 `find_bound_action` 取代手写的优先级分支：quit、列移动、
移列到工作区上下都按「优先 true、再 false、再回退 true」挑选实际绑定的动作；
`MOD_KEYS` 循环 + `modifier_name` 统一修饰键格式化，compositor 修饰键也复用同一函数。
新增 `test_find_bound_action` 覆盖四种绑定组合与空 binds。

---

## 验收

```sh
cargo test -p clarion-config
cargo test -p clarion-ipc
cargo test -p clarion --lib
cargo test --workspace
```
