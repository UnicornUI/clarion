# Clarion ← niri 上游同步评估（2026-12-13）

本文回答两个问题：

1. 能否用最新 niri 仓库替代已停更的 Clavis，作为 Clarion 合成器的上游参考源？
2. 自上次同步以来 niri 有哪些变更值得移植，按什么顺序做、怎么验证、怎么回滚？

结论先说：

> **进度（2026-12-14）：Phase 1–4 全部落地。** Smithay vendor 已升到 `2bfaac35`，
> 服务端按键重复、xdg-deco v2、SolidColor scanout 已接入；Phase 2 移植了尺寸覆盖规则、layer
> 清理、watcher、光标、隐式重绘、触控激活与全屏 layer 语义（`d298b16b` 经核查为 N/A：
> Clarion 没有那组 `unreachable!()` 状态机）；Phase 3 重写了手势落点（居中吸附 + 越界限制）。
> 布局 harness 的 `6d9275d9`/`4cbe17ad`/`cc35f21f` 已对齐（harness 此前漏了解析默认宽度，生产两侧本就一致）。
> Phase 5（配置/IPC/动作面 + overlay 对齐）已全部完成，内容并入 Phase 4 的执行记录。
> Phase 6 已全部完成：锁屏输入法 layer surface、锁屏 popup、`PipeWireStreamAddedV2`、`drm-lease`
> 与 `block-out-from kind="hide"`。Phase 7（spawnserver）也已落地：`Spawner` + 独立
> `clarion-spawnserver` 进程取代 double-fork，`async-process` 负责子进程。阶段 1–7 至此全部完成，
> 剩余是 live 冒烟。
> Phase 4 已全部完成：多 `open-on-output`、`grab-mouse-when-focused`、手写板 FFM、忽略唤醒电源键、
> `focus-window-previous` 的 scope/filter、`skip-animation`、窗口/列移动的 `focus`、移窗/列到新工作区、
> hotkey overlay 参数化绑定，以及 FFM `outputs-only`（早期判为阻塞的结论基于错误预期，实现后与 niri
> 的 `active_monitor_idx` 语义一致）。`cargo test --workspace` 与 vendor 记录审计全绿；
> 改动先在临时分支 `upstream/smithay-2bfaac35` 上完成，已 fast-forward 合并回活跃分支
> `feat/gpui-standalone`；pin 以 `docs/wiki/Development:-Upstream-Sync.md` 为准。
> 下文 §1 的表格记录的是**分析时**（升级前）的状态。

- **可以，而且应该改用 niri `main` 作为唯一的合成器行为上游**，同时**取消 niri-edge 这一层间接引用**。
  niri-edge 现在的存在理由（toplevel ext-image-copy-capture、minimize/genie 分支）Clarion 已经用
  自己的实现取代，fork 自身停在 `7c0b45e2`（2026-11-11）。
- **Clavis 不再是上游**，只保留为历史视觉/交互参考（只读）。
- niri 与 Clarion 已明显分化（布局数学、渲染管线、IPC、Shell 边界），同步只能是
  **概念/逻辑映射 + 逐块移植**，不能 cherry-pick，更不能整包替换。
- 本轮共有 **86 个上游提交**：值得移植 **58 项**（分 7 个阶段），已具备 **8 项**，N/A（文档/CI/注释/构建）
  **15 项**，建议不做或延后 **3 项**，需按 Clarion 结构单独评估 **2 项**。

---

## 0. 移植原则（本轮约束）

本轮已确认的两条原则，优先于下面的任何单项分类：

1. **只要不是设计理念冲突，就对齐 niri**：结合 Clarion 自己的代码结构，把 Clarion 改成 niri 的形状，
   而不是保留两套语义。典型：帧回调节流、尺寸覆盖规则、动作参数、配置键名。
2. **设计理念冲突但目的相同，就按 niri 的行为做 Clarion 自己的实现**：不照抄 niri 代码，但用户可见
   行为必须一致。典型：不可见窗口挂起后的帧回调（Clarion 走自己的 `send_frame_callbacks` /
   `output_schedule`）、全屏下的 layer 处理（Clarion 走自己的 `ScenePlan`）、
   工作区切换动画（Clarion 有 `off/slide/cube`）。

按这两条原则，本文档相对早期分类做了 4 处修正：

| 上游 | 早期判断 | 修正后 | 依据 |
| --- | --- | --- | --- |
| `f7f59fb9` 全屏下跳过非 background layer | 分歧、不做 | **要对齐行为**（Phase 2） | 这不是理念冲突，只是 Clarion `ScenePlan` 的实现顺序不同；输入/焦点/渲染都要按 niri 语义收敛 |
| `46747f7a` 不可见被截屏窗口继续重绘 | 分歧、不做 | **按 niri 目的自行实现**（Phase 4） | 目的相同（cast target 必须有帧回调），但 Clarion 应该做正规的 per-target 定时器，而不是照抄 hack |
| `f4f80681` / `756af421` hotkey overlay | 分歧 | **对齐**（Phase 5） | 参数化动作落地后 overlay 必须显示实际绑定的变体，属实现细节而非理念 |
| `1bff2868` 显示器不活动时恢复 1 FPS | 不做 | **已具备** | Clarion 回退定时器没有 `monitors_active` 早退，语义已等价；Phase 4 改成 `offscreen-fps` 后仍然覆盖 |

**唯一真正的理念冲突**仍然只有：最小化/台前调度由 Shell 驱动、IPC capabilities 是字符串列表、
渲染管线是自研 Vulkan、PipeWire 只做 DMA-BUF。这四项不按 niri 改。

---

## 1. 基线与事实

| 项 | 值 |
| --- | --- |
| Clarion 分支 / HEAD | `feat/gpui-standalone` / `1bc9c66`（2026-12-13 实测） |
| 上次同步记录 | `f61c759`（2026-11-17），见 `docs/wiki/Development:-Upstream-Sync.md` |
| 上次同步的 niri 上游 | `7f81a7f7`（2026-11-10，`v26.04-278-g7f81a7f7`） |
| 上次同步的 niri-edge | `7c0b45e2`（2026-11-11） |
| 本次 niri 参考 | `87b89442`（2026-12-12，`v26.04-364-g87b89442`），即当前 `main` |
| 提交范围 | `7f81a7f7..87b89442`，86 个非合并提交，83 文件 / +4781 −1283 |
| Clarion Smithay | vendored `65aa86fa`，但 `Cargo.toml` 的 `rev` 仍是 `2923f224` |
| niri Smithay | `65aa86fa` → `a38bb709` → `54cf9c10` → `908eee48` → **`2bfaac35`** |
| MSRV | 双方都已是 1.88（`9a27aeae` 无动作） |

niri 的 Smithay 升级对应 5 个提交：`5f503eec`（MSRV 1.88 / xdg-deco v2 / negative guards）、
`ee50accd`（SolidColor scanout、selection avoid rebroadcast）、`0a4060e4`（layer 反向锚点）、
`45fac9b1`（服务端按键重复）、`6072f67d` 依赖的 `54cf9c10`。

---

## 2. 为什么可以放弃 niri-edge

- niri `main` 已包含 `src/handlers/image_copy_capture.rs`，即 ext-image-copy-capture 上游化。
- niri-edge 独有的内容只剩：toplevel capture、minimize/genie、若干本地动画补丁。
  Clarion 的最小化由 Shell 驱动（`SetMinimizeTarget`），台前调度/工作区飞行也是自研，不依赖它。
- niri-edge 本地 checkout 相对 `7c0b45e2` 没有新提交，继续把它当「上游」只会多一层过期镜像。

**建议**：把 `docs/wiki/Development:-Upstream-Sync.md` 的「当前 pin」改为上游 `niri`，
记录 niri-edge 仅作历史；同步时直接对比 niri `main`。

---

## 3. 分叉热图（可移植性）

用「`7f81a7f7` 版本的 niri 文件 vs Clarion 现文件」逐行 diff 的行数衡量，决定移植方式：

| 分叉程度 | 文件（niri 基线行数 / Clarion 行数 / diff 行） | 移植方式 |
| --- | --- | --- |
| 几乎同源 | `src/utils/spawning.rs` 489/485/22；`src/cli.rs` 142/148/38；`src/window/mod.rs` 462/503/57 | 可整文件搬 + 少量适配 |
| 中等 | `src/handlers/layer_shell.rs` 249/283/106；`src/window/mapped.rs` 1435/1638/303；`src/handlers/xdg_shell.rs` 1627/1768/489 | 逐 hunk 对照移植 |
| 高度分叉 | `src/input/mod.rs` 6378/8896/**6568**；`src/layout/tile.rs` 1600/1882/2402；`src/layout/monitor.rs` 2234/2880/2210；`src/layout/workspace.rs` 2126/3794/3454；`src/layout/scrolling.rs` 5779/5998/**4271**；`src/ui/hotkey_overlay.rs` 964/1674/1606 | 只移植行为，代码按 Clarion 结构重写 |

Clarion 还有两个结构性差异，决定了若干上游提交在本仓库「天然不适用」：

1. **滚动/吸附数学已抽到 `crates/clarion-core/src/viewport.rs`（纯函数、可单测）**，
   `src/layout/scrolling.rs` 只是适配层。上游布局数学补丁必须改写进 `clarion-core`。
2. **显示器「关闭」已改为 DPMS 熄屏**（`Clarion::request_monitor_blank` / `monitors_blanked`），
   而 `deactivate_monitors()` 没有调用方，所以 `monitors_active` 实际上恒为 `true`。
   niri 中一切围绕「monitors inactive」的逻辑在 Clarion 里是死路径，只有
   `tty.is_active()`（切到别的 VT）这一半仍然有意义。

---

## 4. 变更分类总表

分类含义：**缺失** = Clarion 无等价代码；**部分** = 有骨架/相邻实现但行为不全；
**已具备** = 已有等价或更强实现；**N/A** = 文档/CI/注释/纯重命名；**分歧** = 与 Clarion 设计
冲突，按 Clarion 方式处理；**待评估** = 结构差异大，需要单独看。

### 4.1 布局与滚动

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `e1dc654c` | view 手势允许越过全部窗口 | 缺失 | `crates/clarion-core/src/viewport.rs:619 snap_gesture` 仍是旧 `snap_points` + 强制推入 leftmost/rightmost 的写法（~689–800）；适配层 `src/layout/scrolling.rs:3610` | 高 |
| `4980def3` | 手势中提前算 `current_view_pos` | 缺失 | `SnapContext`（`viewport.rs:598`）无该字段 | 中（前两项的前置） |
| `f73c1456` | 手势总是加入居中吸附 | 缺失 | Clarion 只在 `centered` 分支推入居中吸附 | 高 |
| `02ee0585` | 只有释放得足够远才限制越界 | 缺失 | Clarion 是无条件限制（旧行为） | 高 |
| `cc35f21f` | 12 个移动列尺寸测试 | 缺失 | `src/layout/tests.rs` 有同构 `check_ops` 与 `SwitchPresetColumnWidth` | 高（纯测试） |
| `4cbe17ad` | 新窗口预设宽度测试 | 缺失 | 同上 | 中（纯测试） |
| `6d9275d9` | 测试 `Op::AddWindow` 传默认列宽 | 缺失 | `src/layout/tests.rs:1474` 传 `None` | 中（纯测试） |
| `ccca568b` | 抽 `Column::width_px_to_proportion` | 已具备 | 已内联进 `crates/clarion-core/src/scrolling.rs:553` | — |
| `2ee57ae7` | 浮动窗口 `MoveColumnToWorkspace` 丢目标 | 已具备 | `src/layout/monitor.rs:1083` 已传 `idx` 与 `activate` | — |

> `e1dc654c` / `4980def3` / `f73c1456` / `02ee0585` 必须**作为一个整体**落地，中间状态都是回归。

### 4.2 窗口规则、尺寸与状态

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `ef54ab54` | 尺寸覆盖规则作用于最大化/全屏 | 缺失 | `ResolvedWindowRules::apply_min_size/apply_max_size`（`src/window/mod.rs:348,361`）**存在但没被调用**：`src/layout/tile.rs:1272 request_maximized`、`:1287 request_fullscreen`、`src/layout/workspace.rs:1557 configure_new_window` | 高 |
| `bb2ef5ce` | 上述行为的 4 个快照测试 | 缺失 | `src/tests/fullscreen.rs` 已有同样 `set_up()`；`Fixture::with_config` 可用 | 高（廉价） |
| `98bb15a9` | 不可见窗口发 XDG `Suspended` 状态 | 缺失 | `src/window/mapped.rs` 无 `mark_visible/mark_invisible`；`Clarion::refresh_window_states`（`src/compositor.rs:5188`）与提交前 niri 完全一致 | 中高 |
| `57fceb56` | 仅设置 Suspended 时不发多余帧回调 | 缺失 | `mapped.rs:1262 send_pending_configure`、`:1306` | 中 |
| `c872f635` | 避免第二次 server state clone | 缺失 | `mapped.rs:1275–1285` 仍是旧代码 | 低 |
| `6b23973d` | 未呈现时清除 primary scanout output | 部分 | `src/compositor.rs:5961 update_primary_scanout_output` 只做 MRU/离屏替换 | 中 |
| `d2b35c84` | `open-on-output` 支持多个 | 缺失 | `crates/clarion-config/src/window_rule.rs:25` 是 `Option<String>` | 低中 |
| `531038d8` | `grab-mouse-when-focused` 规则 | 缺失 | 无该规则；指针路径 `src/input/mod.rs:3516`、`src/input/click_grab.rs` | 低中 |
| `0c0faa57` | `focus-on-type-in-overview` 层规则 | 缺失 | 无该规则；Clarion 总览自己截获 `StageKey` | 低（第三方启动器才有用） |
| `689c1e91` | `block-out-from kind="hide"` | 缺失 | `BlockOutFrom` 仍是标量枚举（`crates/clarion-config/src/appearance.rs:622`）；`should_block_out` 只会涂黑 | 高 |

> 已核实：vendored Smithay `65aa86fa` **已有** `xdg_toplevel::State::Suspended`，
> 所以 `98bb15a9` 不需要先升 Smithay。

### 4.3 帧调度与可见性

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `8cace164` | `offscreen-fps` 规则；取消无条件 1 FPS | 缺失 | `FRAME_CALLBACK_THROTTLE = 995ms`（`src/compositor.rs:194`）仍传给所有 `send_frame`；回退定时器 `:6623`；1 秒 Timer `:3244` | **高**（Firefox 用回调判断遮挡，现状会导致不可见窗口视频降质） |
| `59a6615c` | 节流给 1ms 余量 | 缺失 | 同上 | 低（并入上条） |
| `478daa84` | `force-send-frame-callbacks` 动作 | 缺失 | 无该 IPC/绑定 | 低中 |
| `835d6be8` | `Backend::is_active()`；tty 不活动时不重绘、不置锁定态 | 部分 | 无 `Backend::is_active`；`finish_lock_frame`（`src/compositor.rs:5869`）依赖 `monitors_active`，而它恒为 true → **切到别的 VT 时锁定可能永远不确认** | 中高 |
| `f693a784` | 显示器不活动时也排 estimated VBlank | 分歧/死路径 | `src/backend/tty.rs:1833` 只在真实渲染里排队；Clarion 用熄屏而非断电 | 低（除非 `deactivate_monitors` 获得调用方） |
| `1bff2868` | 显示器不活动时恢复 1 FPS | 已具备 | Clarion 回退定时器根本没有 `monitors_active` 早退 | — |
| `af0f7f38` | winit 模拟断电 | 分歧 | winit 的 `set_monitors_active` 是空操作，Clarion 用 DPMS | 低 |
| `00ba46c5` | estimated vblank 从 Tty 提到核心 | 已具备（更强） | `clarion-timing::scheduling::OutputScheduler` + `src/output_schedule.rs:200` | — |
| `e057f86b` | 帧入队失败时重置 buffer age | 已具备 | `src/backend/tty.rs` 的 `Err` 分支已调用 `reset_buffer_ages` | — |
| `902dc26d` | 更多错误路径丢弃 vblank_frame | 不做（已具备） | Clarion 在每个非提交早退路径都已 `drop(vblank_frame)`，只在 `submit_kms_frame` 返回前保留 | — |
| `46747f7a` | 不可见被截屏窗口继续收到帧回调 | 需适配 | 目的相同：clarion 的 `send_frame_callbacks` 对 cast target 也要求 primary scanout；按 niri 语义在 Clarion 里实现 per-cast-target 回调，不照抄 `ignore_primary_output` | 中 |

### 4.4 输入、绑定与动作

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `a855fd51` | 工作区内移动窗口/列支持 `--focus` | 缺失 | `crates/clarion-ipc` 的 `MoveColumnLeft/Right/ToFirst/ToLast/ToIndex`、`MoveWindowDown/Up`、`SwapWindowLeft/Right`；`crates/clarion-config/src/binds.rs:348`；`src/input/mod.rs:1760–1860`；`src/layout/mod.rs:2266–2335`；`src/ui/hotkey_overlay.rs:329` | 中高 |
| `17111dbd` | 切换工作区可 `skip-animation=true` | 缺失 | 四个 `FocusWorkspace*` 还是无参变体（config `:377`、IPC `:658`）；`src/layout/mod.rs:3613 switch_workspace_on_output_instant` 可直接复用 | 中高 |
| `fd6b7ed1` | `focus-window-previous` 支持 scope/filter | 部分 | IPC 无字段（`crates/clarion-ipc/src/lib.rs:519`）；`MruScope/MruFilter` 已存在于 `crates/clarion-config/src/recent_windows.rs:171`；输入侧只按全局 MRU（`src/input/mod.rs:1728`） | 中 |
| `4d768b78` | `move-window-to-new-workspace-below/above` | 缺失 | 无动作、无布局入口（`src/layout/mod.rs:2657` 只有既有目标） | 中高 |
| `2fbc6f3b` | `move-column-to-new-workspace-below/above` | 缺失 | 同上 | 中高 |
| `c89265c7` | 抽 `Monitor::add_or_reuse_empty_workspace_at` | 缺失（重构） | `src/layout/monitor.rs:568 add_workspace_at` 无复用版本 | 中（前置） |
| `7c3bbdf0` | 抽工作区引用解析 | 已具备 | `Clarion::find_output_and_workspace_index`（`src/compositor.rs:4617`） | — |
| `541d1389` | `focus-follows-mouse outputs-only` | 缺失 | `FocusFollowsMouse`（`crates/clarion-config/src/input.rs:386`）只有 `max_scroll_amount`；`src/compositor.rs:8817` | 中 |
| `a3550fa0` | 抽出指针相关的 FFM 逻辑 | 缺失 | `handle_focus_follows_mouse` 仍收 `&PointContents` 并在内部判 grab | 中（前置） |
| `cd7e90e3` | 手写板也支持 FFM | 缺失 | `src/input/mod.rs:5255`、`:5475` 只更新位置不调 FFM | 中 |
| `04e36733` | 忽略唤醒系统的那次电源键 | 缺失 | `src/input/mod.rs:6532` 硬编码 `Action::Suspend`；`src/dbus/freedesktop_login1.rs` 无 `PrepareForSleep` | 中 |
| `b888f40f` | 接受触控产生的 xdg-activation token | 缺失 | `src/handlers/mod.rs:847` 只查键盘/指针 `last_enter` | 低 |
| `531ffcea` | 抽 `ShouldInterceptResult` 辅助 | N/A | Clarion 有自己的拦截实现 | — |
| `0e0d706c` | `start_key_repeat` → `start_bind_repeat` 改名 | N/A | 纯改名，顺手做 | — |
| `f4f80681` / `756af421` | hotkey overlay 参数化绑定 / 修饰键格式化 | 缺失（需对齐） | `src/ui/hotkey_overlay.rs:303`、`:947`；Phase 5 参数化动作落地后必须能显示带参数的绑定 | 低 |

### 4.5 协议、锁屏与截屏

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `2da4b28a` | 锁屏表面支持 popup | 缺失 | `src/handlers/xdg_shell.rs:unconstrain_popup` 不含 lock root；`ScenePass::LockSurface` 只画锁屏本身；`contents_under` 锁屏分支、primary scanout、dmabuf feedback、帧回调、presentation feedback 都缺 | 中 |
| `886f4294` | 锁屏显示输入法 layer 表面 | 缺失 | `src/scene/mod.rs` 锁屏计划只有 `[LockSurface, LockBackdrop]`；无按输入法客户端过滤 | 中 |
| `398026a8` | IME popup 重定位/消失时重绘 | 已具备 | `src/handlers/mod.rs` 直接 `queue_redraw_all()`，比上游更强 | — |
| `9f68e34f` | `is_layout_obscured_under` 处理 `render_above_top_layer` | 部分 | `is_sticky_obscured_under`（`src/compositor.rs:4137`）有，`is_layout_obscured_under`（`:4155`）没有 | 中 |
| `244951c4` | 全屏下拒绝下层 layer 的 popup grab | 部分 | `src/handlers/xdg_shell.rs:375` 只拒 `place_within_backdrop()` | 中 |
| `f7f59fb9` | 全屏下跳过非 background layer | 部分 | 行为未对齐：`src/compositor.rs contents_under`、`src/scene/mod.rs`、`crates/clarion-scene/src/lib.rs` 仍渲染/命中 Top/Bottom；实现按 Clarion `ScenePlan` 写 | 中 |
| `f3c3c161` | `PipeWireStreamAddedV2` | 缺失 | `src/dbus/mutter_screen_cast.rs` 只报 version 4 + V1；`src/screencasting/pw_utils.rs` 缺 `node-serial` 回退 | 中 |
| `cdd93aa1` | 输出消失时清理已销毁 layer 表面 | 缺失 | `src/handlers/layer_shell.rs:70` 的 `else` 分支是空的 | 中 |
| `99e8152d` | `output { drm-lease }` 配置 | 缺失 | `crates/clarion-config/src/output.rs` 无该字段；`src/platform/device_bridge/tty.rs:855` 只看 non-desktop 属性 | 中（HDR/VR 小众） |
| `3c9833af` | 断开时撤销已租约的连接器 | 缺失 | `platform_connector_disconnected` 没有 `active_leases.retain` | 低中 |

### 4.6 进程启动与基础设施

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `e7b16514` | spawnserver + `async-process`，替代 double-fork | 缺失 | `src/utils/spawning.rs` 仍 `libc::fork` 双 fork；无 `async-process` 依赖 | **高**（`PR_SET_PDEATHSIG` 客户端：bubblewrap/Steam/Flatpak） |
| `6a6a6a79` | spawn 协议校验参数/环境数量 | 缺失 | 依赖上条 | 低 |
| `fdc29c3c` | systemd scope 名去掉 `app-` 前缀 | 缺失 | `src/utils/spawning.rs` 仍是 `app-clarion-` | 低 |
| `310929eb` | 配置文件消失时失效缓存属性 | 缺失 | `src/utils/watcher.rs:171` 返回 `Missing` 但不清 `last_props` → 同名同属性重建可能不重载 | 中低 |
| `d298b16b` | tty 对异常重绘状态更稳 | 缺失（需适配） | Clarion tty 结构不同，按 niri 的判定补齐 | 低 |
| `c8012064` | 重绘失败时不要让锁定失败 | 缺失（需适配） | 与 `835d6be8` 相邻，锁定路径需一并看 | 中 |
| `81367d1c` | winit 用黑色而非透明清屏 | 已移植 | 两处 `render_output` 改用 `Color32F::BLACK`（窗口不透明） | — |

### 4.7 Smithay 与依赖

| 上游 | 内容 | 分类 | Clarion 位置 / 缺口 | 价值 |
| --- | --- | --- | --- | --- |
| `ee50accd` / `54cf9c10` | 升级 Smithay | N/A（基础） | vendor 还停在 `65aa86fa` | 基础 |
| `5f503eec` | Smithay MSRV 1.88 / xdg-deco v2 / negative guards | 部分 | MSRV 已 1.88；但 `XdgDecorationHandler` 无 `decoration_destroyed`（`src/handlers/xdg_shell.rs`） | 高（随 vendor 升级） |
| `45fac9b1` | Smithay 升级 + 服务端按键重复 | 部分（阻塞） | 只有合成器侧 bind repeat；vendored `65aa86fa` **没有** `set_compositor_side_repeat` | **高**（客户端按键重复正确性） |
| `7aa0d0ea` | 重复速率变化时停止进行中的重复 | 缺失 | 依赖上条 | 低 |
| `0a4060e4` | layer 反向锚点修复 | N/A（随升级） | — | 中（影响 Shell bar/Dock 的 layer 定位） |
| `6072f67d` | `SolidColor` 直接 scanout | 缺失（阻塞） | `src/render_helpers/solid_color.rs` 的 `underlying_storage` 返回 `None` | 中 |

### 4.8 文档、CI 与纯注释（N/A）

`4d8ad212`（CI 缓存）、`589bc406` / `73a04441`（错别字）、`d8d9c2dd` / `06c349bd` / `87b89442`
（wiki）、`d09b40e9` / `69a94bd6`（niri 默认配置）、`ce9f8a07` / `37befb69` / `5b2cc0d0`
（注释）、`17adcb0b` / `44d91198`（上游 clippy lint 配置）、`b49c04d9`（baba-is-float 时钟）。

---

## 5. 同步顺序（Phase 0–7）

排序原则（本轮已确认）：

- **Smithay 跟随 niri 排在最前**。它是服务端按键重复、xdg-deco v2、SolidColor 直接 scanout、
  layer 反向锚点修复的前提；拖到后面做，等于所有阶段先在旧 API 上写一遍再改一次。
- 之后按「无依赖 → 有依赖」推进：行为修复 → 布局数学 → 帧调度 → 配置/IPC → 隐私/截屏 → 进程启动。
- 每个 Phase 独立可发布，结束时 `cargo test --workspace` 全绿。
- 布局数学改动集中在 `crates/clarion-core`，保持纯函数 + 单测。
- 每个 Phase 结束更新 `docs/wiki/Development:-Upstream-Sync.md` 的 pin/ledger。

### Phase 0 — 决策与记录（无代码）

- 上游 = niri `main`；niri-edge 降级为历史参考；Clavis 仅作视觉参考。
- 记录新基线 `7f81a7f7 → 87b89442`、86 项分类结论与本文的移植原则。
- **验收**：只改 `docs/`。

### Phase 1 — Smithay 跟随 niri 到 `2bfaac35`（6 个任务 / 7 个上游提交）

这是唯一的前置阶段：后面所有阶段都依赖它的 API。

| 任务 | 上游 | 内容 / 文件 |
| --- | --- | --- |
| 1.1 vendor 替换 | `ee50accd` | 取上游 `2bfaac35` 重建 `third_party/smithay`（保留 `README.realand.txt`、`clarion-smithay.patch`） |
| 1.2 重打本地补丁 | — | 从干净 checkout 重新生成 `clarion-smithay.patch`（8 文件）；预计冲突：`backend/drm/surface/atomic.rs`、`backend/drm/compositor/mod.rs`、`backend/renderer/mod.rs`、`backend/allocator/swapchain.rs`、`backend/session/libseat.rs|pause.rs` |
| 1.3 双 rev + lock | — | `Cargo.toml` 的 `smithay` **和** `smithay-drm-extras` 一起提到 `2bfaac35`（后者现在还是 `2923f224`）；刷新 `Cargo.lock` |
| 1.4 xdg-deco v2 适配 | `5f503eec` | `src/handlers/xdg_shell.rs` 增加 `decoration_destroyed`；修正 `src/utils/mod.rs::update_tiled_state` 里「装饰模式从不重置」的过期推理 |
| 1.5 服务端按键重复 | `45fac9b1` + `7aa0d0ea` + `0e0d706c` | `src/compositor.rs` 持 `KeyRepeat<State>` 并 `set_compositor_side_repeat(true)`；`src/input/mod.rs` 拦截闭包、`start_key_repeat`→`start_bind_repeat`、重载时停止进行中的重复 |
| 1.6 SolidColor scanout + layer 锚点验证 | `6072f67d` + `0a4060e4` | `src/render_helpers/solid_color.rs` 的 `underlying_storage` 返回 `SolidColor`；验证 bar/Dock layer 定位 |

**门禁**：
```sh
python3 -m pytest -q scripts/test_vendor_records.py
cargo check --workspace --locked
cargo test --workspace
cargo test --locked -p clarion-shell
cargo build --locked
(cd third_party/smithay && cargo test --lib --no-default-features rectangle_subtract_rects_many_checks_all_rects)
```
外加 live：HDR、缩放/旋转、VT 切换、直接 scanout、bar/Dock layer 锚点、剪贴板、按键重复。

**回滚**：整阶段一个独立分支；`Cargo.toml` 双 rev + vendor 树 + 补丁一起回退。

### Phase 2 — 零依赖行为修复 + 全屏 layer 语义（9 个任务 / 11 个上游提交）

| 任务 | 上游 | 文件 |
| --- | --- | --- |
| 2.1 尺寸覆盖规则用于最大化/全屏 | `ef54ab54` + `bb2ef5ce` | `src/layout/tile.rs:1272,1287`、`src/layout/workspace.rs:1557`、`src/tests/fullscreen.rs` |
| 2.2 输出消失时清理 layer 表项 | `cdd93aa1` | `src/handlers/layer_shell.rs:70`、`src/tests/remove_output.rs` |
| 2.3 watcher 文件重建失效 | `310929eb` | `src/utils/watcher.rs:171` |
| 2.4 光标已在目标输出时不 warp | `b116e1af` | `src/compositor.rs:1287`、新 `src/tests/pointer_outputs.rs` |
| 2.5 显示器类动作补 `queue_redraw_all` | `85f313e9` | `src/input/mod.rs:2629–2900` |
| 2.6 全屏下 `render_above_top_layer` 的遮挡判断 | `9f68e34f` | `src/compositor.rs:4155`、`src/tests/fullscreen.rs` |
| 2.7 全屏下拒绝下层 layer 的 popup grab | `244951c4` | `src/handlers/xdg_shell.rs:375`、`src/tests/layer_shell.rs` |
| 2.8 全屏下跳过非 background layer（按 Clarion `ScenePlan` 实现） | `f7f59fb9` | `src/compositor.rs contents_under`、`src/scene/mod.rs`、`crates/clarion-scene/src/lib.rs` |
| 2.9 tty 异常重绘状态 | `d298b16b` | `src/backend/tty.rs`（按 Clarion tty 结构） |

另含 `b888f40f`（触控激活 token，`src/handlers/mod.rs:847`），并入 2.6 的提交。

**验收**：`cargo test --workspace`；`fullscreen.rs`、`layer_shell.rs`、`remove_output.rs`、
`pointer_outputs.rs`、watcher 单测；全屏 + top/bottom layer 的输入/焦点用例。

### Phase 3 — 视口手势与布局测试（4 个任务 / 7 个上游提交）

| 任务 | 上游 | 文件 |
| --- | --- | --- |
| 3.1 测试 harness：默认列宽 | `6d9275d9` | `src/layout/tests.rs:1474` |
| 3.2 预设宽度测试 | `4cbe17ad` | `src/layout/tests.rs` |
| 3.3 移动列尺寸测试（12 个） | `cc35f21f` | `src/layout/tests.rs` |
| 3.4 手势整体重写 | `e1dc654c` + `4980def3` + `f73c1456` + `02ee0585` | `crates/clarion-core/src/viewport.rs:598,619`、`src/layout/scrolling.rs:3610` |

**关键**：3.4 必须一次落地；`SnapContext` 增加 `current_view_pos`，保留 Clarion 的 `centered` 分支。
**验收**：居中吸附一定存在；首列内释放夹取到 `leftmost_snap`；越过则允许多一格；`src/layout/tests/viewport.rs`。

### Phase 4 — 帧调度与窗口可见性（9 个任务 / 10 个上游提交）

| 任务 | 上游 | 文件 |
| --- | --- | --- |
| 4.1 `Backend::is_active()` + 锁定确认修复 | `835d6be8` + `c8012064` | `src/backend/mod.rs`、`src/backend/tty.rs`、`src/compositor.rs:5711,5869` |
| 4.2 去掉多余 server state clone | `c872f635` | `src/window/mapped.rs:1275` |
| 4.3 仅 Suspended 变更不发帧回调 | `57fceb56` | `src/window/mapped.rs:1262,1306` |
| 4.4 不可见窗口 XDG `Suspended` | `98bb15a9` | `src/window/mapped.rs`、`src/compositor.rs:5188,5961` |
| 4.5 未呈现时清除 primary scanout | `6b23973d`（翻译语义） | `src/compositor.rs:5961` |
| 4.6 `offscreen-fps` 规则 + 取消无条件 1 FPS | `8cace164` + `59a6615c` | `crates/clarion-config/src/window_rule.rs`、`src/window/mod.rs`、`src/compositor.rs:194,3244,6237,6623` |
| 4.7 `force-send-frame-callbacks` 动作 | `478daa84` | `clarion-ipc` / `clarion-config` / `src/input/mod.rs` |
| 4.8 cast target 的独立帧回调（按 niri 目的自实现） | `46747f7a` | `src/compositor.rs send_frame_callbacks`、`src/output_schedule.rs` |

**风险**：`src/tests/mru_frame_callbacks.rs` 现在依赖 995ms 节流脚手架，需要重写；
`minimized.rs`、`image_copy_capture.rs` 必须回归（cast target 不能被挂起）。
**验收**：新 `src/tests/window_suspend.rs`、`winit_frame_callbacks.rs`、`frame_scheduling.rs`；
运行时验证「在别的 VT 上 `loginctl lock-session` 也能确认锁定」。

### Phase 5 — 配置/IPC/动作面 + overlay 对齐（11 个任务 / 14 个上游提交）

| 任务 | 上游 | 接口变化 |
| --- | --- | --- |
| 5.1 工作区内移动的 `--focus` | `a855fd51` | IPC `MoveColumnLeft/Right/ToFirst/ToLast/ToIndex`、`MoveWindow{Up,Down}`、`SwapWindow*` 增加 `focus: bool`（`serde(default=true)`、`arg(long, default_value_t=true)`）；KDL property `focus=false` |
| 5.2 工作区切换 `skip-animation` | `17111dbd` | IPC 四个 `FocusWorkspace*` 增加 `skip_animation`；KDL property `skip-animation`；复用 `switch_workspace_on_output_instant` |
| 5.3 `focus-window-previous` scope/filter | `fd6b7ed1` | IPC 需要可 serde/clap 的 scope/filter 枚举；shell `spotlight.rs:382` 改构造 |
| 5.4 `add_or_reuse_empty_workspace_at` | `c89265c7` | `src/layout/monitor.rs` |
| 5.5 移动窗口到新工作区 | `4d768b78` | KDL `move-window-to-new-workspace-below [reference] focus=false` |
| 5.6 移动列到新工作区 | `2fbc6f3b` | 同上（列版） |
| 5.7 FFM `outputs-only` + 指针抽取 + 手写板 | `541d1389` + `a3550fa0` + `cd7e90e3` | KDL `input { focus-follows-mouse outputs-only=true; }` |
| 5.8 忽略唤醒电源键 | `04e36733` | 内部动作 `PowerKeySuspend`（不进 IPC）；login1 `PrepareForSleep` |
| 5.9 `grab-mouse-when-focused` | `531038d8` | 窗口规则属性 |
| 5.10 多 `open-on-output` | `d2b35c84` | `open_on_output: Vec<String>` |
| 5.11 hotkey overlay 显示参数化绑定 | `f4f80681` + `756af421` | `src/ui/hotkey_overlay.rs:303,947` |

**注意**：新增动作必须同步 `crates/clarion-config/tests/schema.rs` 的 `ADDED_ACTION_FIELDS/TYPES`
白名单与 `tests/fixtures/schema-v1.rs`，否则 schema 测试失败。
**验收**：KDL 解析、IPC clap + JSON 往返、`src/layout/tests.rs` 动作测试、
`src/layout/tests/animations.rs`（`4d768b78` 的 156 行动画测试）、overlay 单测。

### Phase 6 — 隐私、锁屏与截屏（5 个任务 / 6 个上游提交）

| 任务 | 上游 | 文件 |
| --- | --- | --- |
| 6.1 `block-out-from kind="hide"` | `689c1e91` | `appearance.rs`、`window_rule.rs`、`layer_rule.rs`、`render_helpers/mod.rs`、`layer/mapped.rs`、`window/mapped.rs`、`scene/{tile,closing_window,window_resources,window_snapshot}.rs`、`render_helpers/snapshot.rs`、`ui/mru.rs`、`compositor.rs`（窗口截图） |
| 6.2 锁屏 IME layer 表面 | `886f4294` | `src/scene/mod.rs`、`src/scene/layers.rs`、`src/compositor.rs` |
| 6.3 锁屏 popup | `2da4b28a` | `src/handlers/xdg_shell.rs`、`src/compositor.rs`（contents_under 等） |
| 6.4 `PipeWireStreamAddedV2` | `f3c3c161` | `src/dbus/mutter_screen_cast.rs`、`src/screencasting/pw_utils.rs`（version 5、V1+V2、serial 回退 0） |
| 6.5 `drm-lease` 配置 + 断开撤销 | `99e8152d` + `3c9833af` | `output.rs`、`src/platform/device_bridge/tty.rs` |

**验收**：`image_copy_capture.rs`（hide 不得出现在 cast 与截图中）、`mode_transitions.rs`（锁屏 +
IME/OSK）、dbus 信号单测、schema 测试；live 冒烟 OBS/portal 与锁屏输入法。

### Phase 7 — spawnserver（3 个上游提交，独立分支）

- `e7b16514` + `6a6a6a79` + `fdc29c3c`：`src/utils/spawning.rs`（与 niri 基线仅 22 行差异）、
  `src/main.rs`、`src/compositor.rs`（持有 `Spawner`）、`src/input/mod.rs` 所有 spawn 调用点、
  新增 `async-process` 依赖。
- **验收**：spawning 单测（参数/环境数量校验、scope 名）、live 冒烟 bubblewrap/Steam/Flatpak。
- **回滚**：独立分支，可整分支弃用。

---

## 6. 明确不做 / 延后

| 项 | 理由 |
| --- | --- |
| `0c0faa57` focus-on-type | Clarion Shell 拥有启动台/总览搜索；只有在需要支持第三方 layer-shell 启动器时才做，属能力缺口而非理念冲突 |
| `f693a784`、`af0f7f38` | 围绕「显示器断电」；Clarion 用 DPMS 熄屏，机制不存在。其目的（不活动时不浪费重绘）由 Phase 4 的 `Backend::is_active()` 覆盖 |
| `81367d1c`、`902dc26d` | 已处理：`81367d1c` 移植（清屏改黑）；`902dc26d` 已具备（每条非提交路径都丢弃 `vblank_frame`） |
| `ccca568b`、`2ee57ae7`、`00ba46c5`、`e057f86b`、`398026a8`、`7c3bbdf0`、`1bff2868` | 已具备，不动 |

---

## 7. 测试与验收策略

- 每个任务先写失败测试（行为类）或先补 harness（测试类），再实现。
- 纯逻辑优先放进 `crates/clarion-core` / `clarion-timing` / `clarion-config` 单测，避免只能 live 验证。
- 配置改动必带：`crates/clarion-config` KDL 解析测试 + schema 白名单/fixture 更新。
- IPC 改动必带：clap 解析 + serde JSON 往返。
- 合成器行为改动必带：`src/tests/` fixture 测试（`fullscreen.rs`、`layer_shell.rs`、`remove_output.rs`、
  `minimized.rs`、`image_copy_capture.rs`、`mru_frame_callbacks.rs`、`winit_frame_callbacks.rs`）。
- 每个 Phase 收尾：
  ```sh
  cargo check --workspace --locked
  cargo test --workspace
  cargo test --locked -p clarion-shell
  ```
  涉及 Shell 消费（Spotlight 构造新 IPC 变体）时再加 `cargo build --locked --release -p clarion-shell`。
- 已知基线 flake：`view::dock_folder_tests::dragging_a_file_over_an_open_folder_magnifies_the_app_under_it`
  并行跑整套时失败、单跑通过，不是回归。

## 8. 风险与回滚

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| Phase 1 Smithay | 编译失败 / HDR、scanout、seat 补丁失效 | 独立分支；补丁从干净树重生成；门禁 + live 矩阵；双 rev 一起改 |
| Phase 1 服务端按键重复 | 客户端按键重复异常 | 保留合成器侧 bind repeat 路径直到 live 验证通过 |
| Phase 3 手势中间态 | 吸附行为回归 | 四个提交合成一个单元，一次落地 |
| Phase 4 帧回调重写 | 不可见窗口卡顿/预览失效 | 先落 `is_active` 与 Suspended，再改节流；重写 `mru_frame_callbacks.rs` 作为守门测试 |
| Phase 5 参数化动作 | Shell/Spotlight 编译破坏、JSON 兼容 | 新字段默认值保持旧行为；同步改 shell 构造点 |
| Phase 6 hide | 截屏/录屏全黑或崩溃 | 所有渲染路径统一走 `should_hide`；`image_copy_capture.rs` 守住 |
| Phase 7 spawnserver | 应用启动失败 | 独立分支；旧 double-fork 路径保留一个版本作为回退 |

回滚单位：Phase 1 为 vendor 分支；Phase 2–6 为单任务提交，可单点回退；Phase 7 为独立分支。

## 9. 已确认的决策

1. **上游参考 = niri `main`**，取消 niri-edge；Clavis 仅为历史视觉参考。
2. **Smithay 排在最前，跟随 niri 到 `2bfaac35`**（Phase 1）。
3. **移植原则**：非理念冲突 → 对齐 niri 并改 Clarion；理念冲突但目的相同 → 按 niri 行为做 Clarion 自己的实现。
4. 本轮剩余待定：Phase 6（`block-out-from hide`、锁屏输入法）是否与 Phase 2–5 一起做，
   还是等前五阶段稳定后再开。

## 10. live 冒烟结果（2026-12-14）

合成器 `dd61931e…`（含 `ab0e750` 的 hide 修复），Shell `fd8793c8…`，均为 release 构建，
安装在 `feat/gpui-standalone` 上这轮 46 个提交之上。

| 项 | 方法 | 结果 |
| --- | --- | --- |
| `block-out-from kind="hide"` | 空工作区上 hide / fill 两个绿色浮动窗口，`grim` 截图差分 | 移动 hide 窗口前后差分 **32 px**（≈噪声）；移动 fill 窗口 **710,320 px**（对照）；对 hide 窗口 `screenshot-window` 被拒绝（`window is hidden from screen capture`），fill 窗口截图 784×443 全黑 |
| 服务端按键重复 | `/dev/uinput` 虚拟键盘注入 `KEY_A` 按住 1.2 s | 收 50 个 `a`；首个重复 **236.8 ms**（配置 240）；间隔中位 **20.0 ms**（配置 50/s）；松开后 0 个残留 |
| ScreenCast V2 | 直接调 `org.gnome.Mutter.ScreenCast` 新建会话，`dbus-monitor` 抓信号 | V1 `node-id=156`；V2 `node-id=156 / node-serial=582`；`pw-dump` 中该节点 `object.serial=582`，非 0 回退；接口 `Version=5` |
| spawnserver | `spawn` / `spawn-sh` / 不存在二进制 | 正常执行、`XDG_ACTIVATION_TOKEN` 存在、scope 名 `clarion-spawn-<pid>.scope`（无 `app-`）、失败报错清晰、无残留 helper/僵尸 |
| Phase 4 动作面 | `--skip-animation`、`--focus=false`、新工作区、`focus-window-previous` scope/filter | 全部按设计生效；MRU 受 `recent-windows.debounce-ms`（750 ms）影响，快速切换不更新 MRU |

未做 live（缺硬件/需交互）：锁屏输入法层与锁屏 popup（需锁屏 + IME）、`drm-lease`（需头显）、
HDR（需 HDR 显示/内容）。这些不阻塞合入，记录为后续人工验证项。

## 11. 合并反思（每轮必做）

把上游合并当成一次**架构对照**，不是逐个 cherry-pick。每轮结束前回答下面三问，结论写回本节，
并据此调整下一轮计划。

### 11.1 三问与检查动作

**Q1 设计理念是否相违背？哪边实现更接近目的？能否只借语义、不借结构？**

- 列出上游改动依赖的状态所有权（core 单一事实源 vs layout-local）、渲染模型（声明式
  `ScenePlan` vs 逐层 `render()`）、进程模型（spawnserver vs 直接 fork）。
- 与 Clarion 的既有边界对照：Shell 驱动最小化/台前调度、IPC capabilities 字符串、
  自研 Vulkan 管线、PipeWire 仅 DMA-BUF；以及 core 导航、`ScenePlan`、动画分层。
- 结论必须落到三选一：**对齐 niri 行为** / **保留 Clarion 实现但复制语义** / **不动**，
  并写清理由与回滚成本。

**Q2 迁移是否匹配当前设计？**

- 落点层次是否正确（core / layout / scene / render_helpers / backend / IPC / Shell）。
- 是否绕过现有抽象（`ScenePlan`、core 镜像、`Dock`/`Stage` 自有 UI、`SurfaceAppearance`）。
- 副作用面是否都改到：配置 schema、IPC、Settings、Shell 消费点、fixture、vendor 记录。

**Q3 是否覆盖自有特性，能否反过来优化自有实现？**

- 逐项过一遍自有特性清单（预览、Stage/Expo/Cube、MRU、关闭动画、设置应用、Shell、Xwayland），
  判断是否被新特性影响，以及是否测试过。
- 检查新特性是否暴露自有实现的重复/缺失（共享 helper、契约测试模板、缺失的行为测试）。
- 检查上游是否有更优实现可以替换我们自己的做法。

### 11.2 本轮（Phase 1–7）的设计取舍

| 主题 | niri 做法 | Clarion 形状 | 取舍 |
| --- | --- | --- | --- |
| `block-out-from kind=hide` | 在 `Tile`/`Mapped`/`MappedLayer::render` 各自早退 | 声明式 scene：`TileScene::render` + `SceneLayers` 过滤 | **借语义、改落点**。集中在所有布局共用的 scene 入口，顺带覆盖边框/阴影；比上游分散检查更不易漏（本轮正是漏了 floating 才补到 scene 层） |
| 列移动 `focus=false` | 直接改 layout 内的列索引字段 | core 持有 `ColumnOrder` 镜像 | **新增 core 原语** `move_active_to_keep_index`，保持 core 是导航唯一事实源；不照搬字段操作 |
| `skip-animation` | 一个 `animate: bool` 关掉 workspace-switch 动画 | 动画分层（switch / Stage 飞行 / cube） | **只关 workspace-switch**；键盘切工作区不触发 rail 飞行（飞行只在点卡片路径），所以不存在“关了动画还在飞”的缺口 |
| 锁屏 IME layer | 渲染函数内按 client 过滤 layer | `OutputScene` + `ScenePlan` | **按声明式模型重写**：`SceneInputs.lock_screen_layers` 只在有 IME client 时加 Overlay/Top pass，`SceneLayers.lock_screen_client` 做过滤；plan 可单测 |
| spawnserver | 构造时立即起子进程 | 同一个 `Spawner`，测试里每次构造都创建一个 compositor | **保持 lazy**（否则几百个 fixture 各起一个进程）；建议生产侧再加 eager（见 11.4） |
| 服务端按键重复 | Smithay `KeyRepeat<State>` | 同 | **对齐**；IME grab 不转发重复与上游一致，记录为已知行为 |
| `drm-lease` / `outputs-only` / ScreenCast V2 | 各自配置键/信号 | 有独立 backend/设备桥 | **无冲突**，按 Clarion 形状落地；补齐了断开时撤销租约这一安全修复 |

### 11.3 自有特性覆盖矩阵

| 自有特性 | 本轮新特性的影响 | 现状 |
| --- | --- | --- |
| Dock hover 窗口预览（`WindowPreviews`） | `hide` | 预览固定用 `RenderTarget::ScreenCapture` 采样，隐藏窗口产出空元素 → 不显示，安全 |
| MRU / 窗口切换 | `hide` | 用 `RenderSnapshot`（`should_block_out`）→ 黑位、标题隐藏；与 niri 的取舍一致（保留槽位稳定布局） |
| Stage / Expo / Cube 快照 | `hide` | 同上黑位。可选改进：改画空槽（产品决策，见 11.4） |
| 关闭动画 | `hide` | 不预渲染 blocked-out 副本、`render` 返回空列表（已实现） |
| Stage Manager rail | `move-window-to-new-workspace` | 复用 `Monitor::add_or_reuse_empty_workspace_at`；插入路径与交互移动共用，去重成功 |
| 设置应用 | `drm-lease`、`outputs-only` | **未暴露**，目前只能写 KDL（见 11.4） |
| Shell / Spotlight | `focus`、`skip-animation`、`FocusWindowPrevious` scope/filter | 构造点已同步；`skip-animation` 未进命令目录（可选） |
| Xwayland satellite | spawnserver | 有意不走 spawnserver（需要 fd 传递）；`CHILD_DISPLAY` 语义不变 |
| 输出预览 / 会话恢复 | 新输出字段 | `drm-lease` 默认 false，不影响既有预览/恢复路径 |

### 11.4 优化机会（按优先级）

1. **[高·已完成] `FocusWindowPrevious` 行为测试**：mock 客户端新增 `set_app_id`，新增
   `src/tests/focus_previous.rs`，覆盖 `scope=workspace`（跳过其它工作区）、`filter=app-id`
   （跳过其它应用）与“无匹配候选保持焦点”三个用例（`recent_windows.debounce_ms = 0`）。
2. **[高·已完成] 设置应用暴露 `drm-lease` 与 `focus-follows-mouse outputs-only`**：显示器页新增
   “DRM 租约”开关（走 15 秒预览确认，与启用/禁用输出一致）；输入页新增“指针”区，包含
   “焦点跟随鼠标”和“仅切换显示器”两个开关（后者仅在启用时可用，关闭时一并清除
   `outputs-only`，避免 KDL 里留下隐含启用的节点）。两者各有 roundtrip 测试。
3. **[中·已完成] `Spawner` 生产侧 eager**：新增 `Spawner::eager()`，线程启动时先准备好
   spawnserver；`State::new` 接收 `Spawner`，`main` 传 eager，测试继续传 lazy
   `Spawner::new()`。`initial_spawnserver` 有单测（lazy 不启动子进程、eager 会准备）。
4. **[中·已完成] schema 契约模板化**：新增 `assert_added_field(actual, previous, FieldSpec)`，
   覆盖 LayoutPart / BackgroundEffectRule / Touchpad / StageManagerPart / StageManager /
   OverviewPart / FocusFollowsMouse / FocusWorkspace* 的单字段新增断言；多字段新增
   （WindowRule、Action、HotCorners）保留原写法。
5. **[中·已完成（文档）] clap 大枚举**：保留 16 MiB 测试线程；已在 `CONTRIBUTING.md` 写明
   原因与“不要在枚举生成/拆分前调低”的约束。生成式子命令表仍留作长期项。
6. **[低·已完成] Stage/Expo 的 hide 表现**：产品决定 = **空槽**。`kind=fill` 继续画黑块；
   `kind=hide` 在 Stage/Expo/Cube/MRU 等预览里保留槽位但不画内容（背景透出）。实现上
   Stage Manager 的卡片纹理改走 `RenderTarget::ScreenCapture`（此前用 Output，会把被 hide
   的窗口内容缓存进卡片），`RenderSnapshot` 对 `should_hide` 直接返回无纹理。测试：
   `a_hidden_window_leaves_an_empty_slot_in_the_rail_card`（红窗口在卡片里消失）+
   `hidden_windows_keep_the_slot_but_paint_no_preview_content`。
7. **[低·已完成] `drm-lease` 撤销的单元测试**：抽出 `backend::tty::leases_to_revoke`，
   `platform/device_bridge` 的断开路径调用它；单测覆盖“任一 connector 断开 → 其租约被撤销、
   无关断开不动租约”。

### 11.5 过程教训

- **不要凭假设判阻塞**：`outputs-only` 第一轮被记为“缺 core 原语”，实际 `focus_output` +
  desktop transition 已具备语义；应先写最小失败测试确认缺什么。
- **策略要落在共享抽象上**：`hide` 先加在 `Tile::render`，而 floating/dwindle 走
  `tile.scene().render`；新增渲染策略前先枚举所有到像素的路径。
- **大枚举动作要单个推进**：一个动作变体会牵动 schema 契约、clap、解析快照、Shell 构造点；
  一次只改一个变体、跑通契约再下一个。
- **上游无测试的提交要留审计**：例如锁屏 popup 上游无测试，本轮记录了最小可测路径与已知缺口。

### 11.6 本轮结论

对齐了用户可见行为，同时保留 Clarion 的四个边界（Shell 驱动最小化/Stage、IPC capabilities、
Vulkan 管线、PipeWire DMA-BUF）；发生结构性分歧的 3 处（hide 落点、`focus=false` 原语、
锁屏 IME 过滤）都按 Clarion 架构重写，并反向发现/修复了上游检查点不适合我们的问题。
下一轮开始前先处理 11.4 的 1、2 两项（都是“自有特性没测到/没暴露”的问题，而非上游移植本身）。

## 12. 2026-12-26 一轮（niri `7ad955d7`）

参考 niri `main` `7ad955d7`（2026-12-24），基线 `87b89442`，共 31 个提交；Smithay
从 `2bfaac35` 提到 niri 当前 pin `907cdaa7`。

### 12.1 分类摘要

- **N/A（文档/打包/Nix/wiki/default-config/图标）**：`a218f7e0`、`9c80f4c2`、`05a5f8d7`、
  `db46c447`、`50438d69`、`7763706e`、`1c42182a`、`a39237aa`、`042784b7`、`dd622d1f`、
  `dc43d1b9`、`5e10102d`、`f40fc5c9`、`5e0e288e`、`0c0f0195`、`e94de141`、`7ad955d7`。
- **Smithay**：`a5ccae64`、`c30b0bfc`、`533214c0`（cursor 越界写修复、`drm-lease` None、
  libdisplay-info 0.4、winit beta.5/tablet pad）→ 已随 vendor bump 与 API 适配落地。
- **已移植**：`5737cb4d`（unmap snapshot 清理）、`9f38f682`（GlobalShortcuts 仅键盘）、
  `bd5b30cc`（绝对 `XDG_RUNTIME_DIR`）、`0a7be692`（`-restricted` socket）、
  `73f503ec`（截图 `send-notification`）、`34aa9f53`（`focus-panel-next/previous`）、
  `d9656a7b`（`wp_pointer_warp_v1`）、`a5920c9c`（1s 定时器清扫 renderer cache）、
  `c8c137d1`（空工作区首列 view offset）。
- **已追加移植**：`c438d344`（`xx-hotkey-v1`）。合成器实现协议（仅向非 restricted
  客户端暴露 global、配置/portal 绑定遮蔽、serial 接入 xdg-activation）；GPUI Shell
  通过 `clarion-shell/src/hotkeys.rs` 注册 Spotlight 的 `Super+Space`，触发后走
  `Action::Launcher`。用户 KDL 里同 trigger 的绑定需移除，否则会按设计遮蔽 Shell 注册。

### 12.2 三问

**Q1 设计理念是否相违背？**

- Smithay 升级是上游对齐，不引入第二套渲染/输入模型；winit beta.5 的 `EventLoopAsFd`
  包装照搬 Smithay 自身 backend。
- 截图通知沿用 Clarion 的 `ScreenshotSaveOptions` 管道（上游是函数参数），portal 抓取
  强制不通知；行为一致、落点不同。
- renderer cache 清扫复用 Clarion 已有的 `sweep_renderer_textures`/winit import prune，
  只把触发点接到 1s fallback timer；没有新增第三套缓存。
- 绝对 `XDG_RUNTIME_DIR` 只拒绝相对路径，保留 Clarion 文档化的 temp 回退（上游直接失败），
  属于安全语义对齐、不改变异常会话的可用性。
- `-restricted` socket 复用既有 `ClientState.restricted` 语义，不新增过滤层。
- `focus-panel` 与 `wp_pointer_warp` 直接对齐 niri，落点分别在 Clarion 的 layer focus
  字段与 `contents_under`/`move_cursor`。
- `xx-hotkey-v1` 已追加：它改的是输入授权面而不是渲染/布局；按上游策略隐藏给受限客户端、
  配置/portal 绑定优先、serial 接入 xdg-activation。Shell 只注册自己的 Spotlight trigger，
  不暴露其他能力。

**Q2 迁移是否匹配当前设计？**

- 改到的层次：config/IPC（schema 与 serde）、input/do_action、handlers（session lock、
  pointer warp、GlobalShortcuts、xx-hotkey 与 xdg-activation serial）、compositor 状态、
  backend 清扫、layout/scrolling、screenshot UI/capture；`ScenePlan`、core 导航、
  Stage/Expo 未动。
- 没有绕过现有抽象：截图仍走 `ScreenshotSaveOptions`，cache 清扫仍走 backend 方法，
  网络/窗口/输入仍用 Smithay 公开 API。
- 副作用面已同步：`clarion-shell` 的截图动作构造、Spotlight、IPC 测试、layout 快照、
  hardware tests 的 `open_native` 调用。

**Q3 是否覆盖自有特性？**

- Stage/Expo/Cube/MRU：本轮无场景/预览改动，不受影响；`hide` 结论沿用上一轮。
- 设置应用：没有新配置项（截图 flag 是 bind/IPC 级，不是设置页项）。
- Shell：截图命令显式传 `send_notification: true`，默认 UX 不变；通知仍由 compositor
  在编码完成后发出。
- 缓存：没有新增/删除 UI 层缓存；renderer cache 清扫是复用既有路径，避免 idle/关屏时
  DMA-BUF 堆积。
- 反向优化点：`focus-panel` 与截图 flag 都没有改动 core；`xx-hotkey` 按上游策略隐藏给
  受限客户端，Shell 只注册自己的 Spotlight trigger，不把新全局变成通用能力。

### 12.3 门禁

- `cargo check --workspace --tests`：通过，无新增警告。
- `cargo test --workspace`：**2640 passed / 0 failed / 202 ignored**（`clarion` lib
  1302/198、`clarion-shell` 534/2、`clarion-config` schema 全部通过）。
- `cargo build --locked --release -p clarion -p clarion-shell`：通过（含 xx-hotkey
  与 Shell 注册）。
- `python3 -m pytest -q scripts/test_vendor_records.py`：通过（Smithay rev/patch 记录）。
