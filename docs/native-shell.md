# 原生 Clarion Shell

`clarion-shell` 是采用 macOS 风格界面的 Rust/GPUI 客户端，保留 Clarion 品牌，与合成器分别拥有自己的事件循环与 GPU 资源。
桌面状态、窗口管理、输入路由、背景效果、颜色管理和呈现调度由合成器管理。
Shell 通过 Clarion IPC 接收桌面快照并发送动作，通过 layer-shell 声明栏、Dock 和面板角色。

## 进程与资源

一个 Shell 进程管理所有输出，共享应用目录、偏好、通知、托盘和剪贴板历史服务。
应用面板直接使用 `clarion-launcher` 的 catalog、launch 和 preferences 模块，不启动
单独的启动器可执行文件。主进程持有运行时命令 socket 的锁；重复启动不能替换已有连接入口。

栏使用 `clarion-shell` namespace 和 Top 层，不请求键盘焦点；Dock 为 `clarion-dock`。
临时交互面板为 `clarion-panel`，打开时在 Overlay 层按需请求键盘，关闭时释放其表面；
桌面偏好设置采用独立的普通窗口角色，失焦时保留窗口。
合成器保留对这些明确角色的输入、工作区和全屏策略，不能依靠普通窗口标题判断。

`--preview` / `--demo` 使用普通窗口和示例数据，不连接真实剪贴板、桌面 IPC 或 D-Bus。
正式桌面的全局命令继续发送到 `$XDG_RUNTIME_DIR/clarion-shell.sock`，兼容旧 Realand 名称。
`clarion-shell-msg` 是同仓库的原生 Rust 客户端（`clarion-shell/src/bin/clarion-shell-msg.rs`，
随 `clarion-shell` 包一起构建），保留裸行命令协议；安装器不会自动启动第二个 Shell 来执行命令。

命令目录和参数解析由 Rust 侧 `shell_commands.rs` 统一生成：`clarion-shell-msg commands`
返回带 `protocol: 1` 的 JSON 目录（每条命令含 `name`、`aliases`、`kind`、`usage`、参数类型
及取值范围）。`state` 返回合并后的系统快照；`volume` / `brightness` / `media` / `power` /
`trash` / `facts` 支持 `get` 与动作子命令，例如：

```sh
clarion-shell-msg volume get
clarion-shell-msg volume set 42
clarion-shell-msg brightness set 70
clarion-shell-msg media play-pause
clarion-shell-msg power profile balanced
clarion-shell-msg power charge-limit 80
clarion-shell-msg power suspend
clarion-shell-msg trash get
clarion-shell-msg facts get
clarion-shell-msg config get /theme
clarion-shell-msg config set /dock_size 56
clarion-shell-msg watchdog
```

查询和动作返回单行 JSON；失败统一为
`{"ok":false,"error":{"code":"...","message":"..."}}`。需要 UI 状态或系统服务的命令由
socket 线程向 GPUI 主线程发送 `Event::ShellCommand` 并等待一次性回复；`commands`、
`frames`、`views`、`memory` 仍直接在 socket 线程回答。`clarion-shell-msg` 默认美化输出 JSON，`--json`
输出原始单行，`ok` 仍用于兼容旧面板命令的静默确认；`preferences-patch`、`set-wallpaper` 和
无参数裸行面板命令保持原有线协议。`media` 的 JSON 只报告 `has_art`，不把封面 PNG 字节塞进
回复；`state` 不包含媒体二进制数据。

`config get <path>` / `config set <path> <value>` 走 `Preferences` 的 JSON pointer：路径必须以 `/`
开头（例如 `/theme`、`/dock_folders/0/display`），只允许修改序列化偏好里已经存在的字段；
`set` 的值能解析为 JSON 时按布尔/数字/数组等提交，否则作为裸字符串。写入仍经过
`Preferences::apply_patch` 与校验，再走同一套偏好发布/保存流程；`Preferences` 的序列化字段
与 `PATCH_KEYS` 有审计测试，任何新设置项都必须可经补丁与 `config set` 修改（`wallpaper_dir`
此前遗漏已补齐）；`clarion-settings-core` 的审计测试还要求 `CommonSettings` 每个字段都
出现在 `apply()` 的 `changed!/scalar!/pair!` 中（`border_gradient_in` 曾漏写并已修复）。
`clarion-shell/tests/settings_audit.rs` 还要求每个 `Preferences` 字段被 Shell 读取，或列在
`LOCKED_PREFERENCE_FIELDS` 并在设置页以 `locked_row` 显示禁用开关与“当前版本尚未实现”
（目前 `bar_auto_hide`、`show_downloads`）。`watchdog` 由界面线程回答并返回 `last_tick_age_ms`，用于区分命令线程存活与
界面线程卡住。

## 面板注册表

`clarion-shell/src/panel_registry.rs` 是所有内置面板的单一 manifest 表：
`Panel::manifest_id()` 返回稳定 id（`apps`、`spotlight`、`notifications`、
`controls`、`battery`、`media`、`resources`、`preferences`、`screenshot`、`tray`、
`dock`、`dock-trash`、`dock-folder`、`dock-folder-menu`、`dock-overflow`、`system`、
`about`、`info`、`open-with`），manifest 记录 `zone`（Launcher/Bar/Dock/Desktop/Window）、惰性
`view` 类别（Launchpad/Window/NotificationCenter/Menu/Popup）、可选的普通窗口角色
（目前只有 Preferences 的标题与 `app_id`）以及 `PanelOpenEffects`（刷新目录、确保
剪贴板、刷新机器信息、通知已读、托盘菜单请求、Dock 最近文档）。内置 manifest 与后
续扩展共用 `PanelRegistry::register` 的查重/非空校验。

`Host` 持有 `PanelRegistry`。`Host::open` 在做任何 `discard`、服务/后端请求或
`open_window_sync` 之前检查 manifest 的 `enabled`：禁用面板静默不打开，且不关闭当前
已打开面板；未注册面板显示错误横幅。`Host::set_panel_enabled(id, enabled, cx)` 更新
运行时状态（目前不持久化、没有设置页/IPC 开关），禁用当前打开的面板时走正常
`Host::close` 退场与清理。`ViewState::panel_manifest` 由 `Host::snapshot()` 从注册表
解析，`view.rs` 用它的 `PanelView` 做顶层惰性分发与菜单圆角判断；具体面板内容的渲染
仍在 `view.rs`，布局/render 细节仍在 `app/panels.rs`，关闭动画和命令映射也保持原处。
注册阶段只存元数据，`ShellView` 仍只在打开时于 `open_window_sync` 内创建。

面板 manifest 是面板类型级元数据，不绑定显示器；实际实例仍由 `Host::open` 选择
`dispatch_output` 或当前输出，并按该输出尺寸布局。按输出分别启用/禁用尚未纳入本轮，
当前 `enabled` 是全局状态。

## 系统状态服务

系统状态不再由一个轮询线程收集，而是统一在 `clarion-shell/src/services/`：

- `runtime.rs`：一个 `async-executor`，两个 `clarion-svc-*` worker；zbus
  session/system 连接共享，阻塞工作走 `unblock`。
- `actor.rs`：统一的 `next_wake`（命令 / 去抖信号 / 低频 fallback）和
  `signals_from` / `drain_signals` / `proxy` 辅助。
- `system/`：`clock`、`backlight`、`audio`、`power`、`network`、`bluetooth`、
  `mpris`、`resources`、`trash`、`facts` 各一个 actor；`state.rs` 定义领域状态、
  `SystemUpdate` 与 `SystemCommand`，`mod.rs` 是唯一路由。`resources` 每 1.5s 采样
  CPU/内存/load/uptime/频温并维护 40 个样本历史，GPU 每 ≥3s 优先读取 `nvidia-smi`
  （`unblock` 线程）或 DRM sysfs，写入 `SystemSnapshot.resources`；`state` JSON 同步
  暴露 `resources`（CPU/内存/GPU 百分比、显存、温度、负载与 uptime）。

约束：

- 真实状态一律来自 D-Bus、sysfs、PulseAudio 协议或 inotify；不要新增周期性
  `wpctl`/`pactl`/`nmcli`/`bluetoothctl`/`playerctl`/`brightnessctl` 轮询。
  一次性动作（清空废纸篓、远程封面 `curl`、会话动作）可以保留为命令。
- 阻塞客户端库保留命名线程：`clarion-clipboard`、`clarion-audio-pulse`、
  `clarion-audio-events`、`clarion-backlight`。其他 actor 跑在共享 runtime 上。
- 新增领域时：在 `system/` 加 actor，实现 `Sender<Event>` + `Receiver<SystemCommand>`，
  在 `system/mod.rs` 的路由里登记，并让 `Host::apply_system_update` 处理新的
  `SystemUpdate`（包括 `Dirty` 位）。不要在 backend 里恢复 `system_worker`。
- `SystemSnapshot` 仍是 UI 合并视图；领域补丁不能绕过 `SystemUpdate` 直接改 GPU/UI。
- `mpris` 的标题为空时用 `xesam:url` 兜底：本地文件显示去掉扩展名的文件名，网络流只
  显示站点 host，不泄露 URL path/query；仍没有名字才隐藏媒体条目。顶栏的正在播放
  芯片需要实时 MPRIS 状态，所以 `mpris` 始终 interest=true；`network` / `bluetooth`
  仍只在控制中心（`Panel::Controls`）打开时保持 fallback/信号唤醒。Host 通过
  `SystemCommand::SetInterest` 开关（初始 `(media: true, network: false)`），打开
  控制中心会立即触发一次网络读取。`clock` / `audio` / `power` / `backlight` /
  `resources` / `trash` 常驻以维持顶栏、媒体芯片、硬件按键 OSD 和 Dock 废纸篓图标。
- 顶栏左侧媒体芯片只在有媒体条目时显示（圆形封面、截断标题/艺术家、9 根律动波形；
  播放时由子实体低频率推进（约 800ms/步，避免整条 bar 重绘吃掉 CPU），暂停/减少动效
  时静止），点击打开 `Panel::Media` 卡片；右侧资源
  芯片始终显示与 bar 图标同尺寸的 CPU/内存/GPU 细环（默认 22px/2.6px，track 可见）
  与双行文本列（11px 标签在上、13.5px 百分比在下；不可用显示 `—`），
  点击打开 420×760 可滚动 `Panel::Resources` 卡片：系统头 + uptime pill、CPU/内存
  大号百分比 tile 与 sparkline、GPU 卡片（负载/显存/温度/时钟）、CPU/GPU 温度格、
  存储列表（用量/meter）、最耗资源应用（字母头像/CPU meter/CPU%/RSS）。
- 信号订阅必须走 `actor::signals_from`：它先把 well-known name 解析成当前 owner 的
  unique name 再建 match rule。zbus 的客户端匹配无法比较 well-known sender，而同一个
  连接上的每个订阅都会收到「为别的订阅投递」的消息；用 well-known rule 订阅会让
  power/network/bluetooth 互相唤醒，服务不在时还会退化成 catch-all。名字当前没有
  owner 时订阅返回空流，靠 actor 的 fallback 刷新兜底（服务重启后最多一个 fallback
  周期才恢复事件驱动）。
- 诊断：`clarion-shell-msg frames` / `clarion-shell-msg views` /
  `clarion-shell-msg memory`（JSON）。
  `frames` 保留 240 帧环，报告 build/interval 分位数、FPS 与 jank，并在可连接合成器时
  附带 `compositor_frame_timings`（合成器每输出呈现/调度统计），便于与 Shell 帧环并排
  对照。`views` 按
  surface 汇总 `frames_last_second`、`age_ms`、`animating`、`build_ms` 分位数、
  `interval_ms` 与尺寸/显存估算，用于找空闲仍在重绘或构建过慢的 view。
  `memory` 的 `shell_surfaces` 列出每个 shell surface 的物理尺寸和
  `estimated_swapchain_bytes`（按 4 张 RGBA swapchain 估算）；这是 4K 显存
  预算的审计入口，不能把它当成驱动实际分配值。surface 关闭或输出移除时
  对应记录会被丢弃，所以 `shell_surfaces` 只描述仍然存活的表面。
  每 surface 预算（`width × height × 16`，与 `estimated_swapchain_bytes` 一致）：

  | surface | 物理尺寸示例 | 4×RGBA 估算 |
  | --- | --- | --- |
  | desktop（4K） | 3840×2160 | 132,710,400 B（126.6 MiB） |
  | desktop（3200×2000） | 3200×2000 | 102,400,000 B（97.7 MiB） |
  | dock | 2970×247 | 11,737,440 B（11.2 MiB） |
  | bar（4K） | 3840×40 | 2,457,600 B（2.3 MiB） |
  | 内容尺寸面板 | 例如 420×520 | 3,494,400 B（3.3 MiB） |

  2026-12-30 双输出空闲实测（HDMI-A-1 3840×2160 + eDP-2 3200×2000）：
  `shell_surfaces` 合计 263,090,880 B（约 250.9 MiB），进程 PSS 约 182–215 MiB、
  RSS 约 260–304 MiB；该会话走 NVIDIA 专有驱动，DRM fdinfo 不报告 `drm-memory-*`
  （`gpu_memory_kib` 为 0）。`resource-check.py` 在 `nvidia-smi` 可用时查询目标
  PID 的进程级 VRAM 并执行 512 MiB 预算：同一双输出空闲会话实测
  `clarion-shell` 341 MiB（原始进程），比 swapchain 估算高约 90 MiB；由于
  NVIDIA 不提供 per-surface fdinfo，本轮不据此移植旧 renderer 补丁（GPUI BASE
  已有分块路径渲染），需要更细粒度测量时再决定。不要新增全输出 GPU 表面；
  面板/OSD/通知保持内容尺寸。
  `M_ARENA_MAX` A/B（同代码，重启后空闲 35 s 采样）：arena 1 PSS 178.4 MiB /
  RSS 256.8 MiB，arena 2 PSS 181.9 MiB / RSS 260.3 MiB，线程同为 32、子进程 0；
  保留 arena 2 以减少多 worker 分配争用。glibc `M_MMAP_THRESHOLD` 固定为 512 KiB，
  避免首次大块释放后动态阈值升高，把壁纸/图标等一次性缓冲留在 arena 顶部；Shell 与
  Settings 启动时都配置。Shell/Settings 的 `clarion-residency` 还会在启动 8s、再
  52s、之后每 10 分钟释放只读文件映射程序代码（只处理 loader 列出的自身与 ≥16 MiB
  库，pagemap 确认整段没有私有/可写页才 `MADV_DONTNEED`；字体与数据映射不碰，代码
  仍留在 page cache）。2026-12-31 双输出空闲实测（重启后）：启动 2s PSS 164.8 MiB /
  RSS 245.4 MiB / file PSS 84.3 MiB，10s 151.6 / 177.9 / 69.3，65s 149.5 / 175.6 / 67.0；
  释放只降文件代码页，匿名堆不回收。`diagnostics.rs` 的
  `documented_swapchain_budget_table_and_thresholds` 测试把上表的前五类
  4K/3200×2000/Dock/Bar/面板估算和 260 MiB 合计、160 MiB 单屏阈值固定下来；
  驱动 fdinfo 在 i915 会话中只给出全 0 的 `drm-*` 计数，因此实际显存仍需在
  报告 `drm-memory-*` 的驱动上复核。
  同一份报告里的 `service_wakes` 按 actor 名给出唤醒次数和平均频率。空闲基准
  （2026-12-30，双 4K 输出，整进程 ~1.6% CPU）：`bus` <1/s（只有 2s 托盘刷新和
  真实事件）、`zbus` 10–25/s（共享连接 executor 的 tick，随托盘项数量和托盘
  刷新那批 D-Bus 往返变化）、`network` 偶尔到 ~2/s（NetworkManager 自身的
  PropertiesChanged），其余 actor 都低于 0.2/s（只有 fallback）。某个领域 actor
  持续出现 1/s 以上就检查是否信号订阅串台（见下面 `signals_from` 的约束）。

资源纪律补充：

- Layer surface 永远拿不到 GPUI 的 active 状态，因此 `window_options` 对真实
  layer surface 设置 `inactive_frame_interval: None`，Bar/Dock/Desktop 动画按输出
  刷新率运行；`--preview` 普通窗口保留默认 inactive 节流。
- 平台侧 `set_input_region` / `set_glass_region` 在 Wayland 后端按整像素质
  region 归一化（排序、去重、剔除被包含矩形）并缓存 last-region，相同就完全不
  创建 `wl_region`/commit；glass region 变化只提交一次表面状态，不再调用
  `request_redraw`。圆角逐行展开在 Shell 的 `rounded_region` 中生成，平台默认
  圆角也沿用逐行矩形。
- glibc `M_ARENA_MAX` 设为 2（此前为 1）；Host 在最后一次状态变化 30 秒后做一次
  性的 `malloc_trim(0)`，之后回到完全 park，不形成周期唤醒。
- `python3 scripts/resource-check.py --seconds 5` 只读采样运行中的 Shell，
  对空闲 CPU（默认 ≤5%）、PSS（≤384 MiB）、RSS（≤512 MiB）、线程数（≤48）、
  子进程数（0）以及可用时的 NVIDIA 进程级 VRAM（≤512 MiB）给出退出码；可用
  `--pid` 指定进程。
- `python3 scripts/check_shell_durations.py` 对 `clarion-shell/src` 生产代码里的
  `Duration::from_millis` 字面量做 ratchet（忽略测试模块与 `_tests.rs`），新增动画/
  超时常量需同步更新 `scripts/shell_durations_baseline.json` 或改用命名常量。

`services::bus` 的循环是**事件驱动**的：`commands`、托盘注册、owner 刷新、
菜单重载四条 channel 用 `select_biased!` 等待，超时取
`next_deadline`（2s 托盘刷新与最近一条通知过期时间的较小者），不再有 50ms
固定 tick。壁纸线程（`wallpaper_surface.rs`）同样空闲时 `poll(-1)`，只有正在
播放过渡时才按 25ms 出帧；`WallpaperSurface::set` 通过 eventfd 唤醒它。合成器注册
`wp_alpha_modifier_v1` 后，Fade 过渡改由输出上方常驻映射的透明 overlay 完成：overlay
空闲挂 1×1 透明 shm buffer，过渡时新图以 alpha multiplier 0→1 淡入，base 旧图保留
到结束再换新，只提交 alpha/damage，不再每帧整屏 CPU 合成；所有输出先完成解码再用同一
时刻启动动画，避免单屏跳帧。分数缩放使用 `wp_viewporter` + `wp_fractional_scale_v1`，
viewport destination 跟逻辑尺寸、buffer 按 preferred_scale 解码，缩放事件等 configure
再重绘并在 configure 时拉伸旧 buffer 覆盖新逻辑尺寸，避免缩放窗口期只覆盖部分屏幕；
其他过渡或没有该协议时保留 CPU `compose_frame_into` 回退，并复用输出缓冲避免每帧
整屏分配。GPUI display 变化通过
`App::observe_displays` 立即触发 `reconcile_outputs`，输出尺寸仍以合成器
`LogicalOutput` 为准，避免分数缩放后 GPUI bounds 缓存滞后。命令
socket（`backend.rs`）用 `poll(POLLIN, 1000ms)` 等连接，不再每 20ms 空转。

## Dock 偏好迁移

原生 Dock 在固定应用和运行应用之后，按最近使用顺序补充最多三个仍已安装的应用；
桌面偏好的「最近使用」开关控制此补充，`show_recent_applications=false` 时关闭。开启后
最近应用拥有独立槽位：固定应用放不下时先折叠进溢出磁贴，不会挤掉最近应用；重复条目
和已卸载应用不会占用名额。
`use_original_icons=true` 保留应用的系统图标；关闭后使用随安装包提供的开放许可图标，
按常见应用用途和类别选择。图标路径在首次使用时解析并缓存，不在悬停或每次重绘时扫描目录。
`minimize_into_app=false` 会撤销应用图标的最小化目的地，交由合成器选择默认目的地；
不会把窗口缩进其他应用的图标。运行标记、Dock 位置/大小、自动隐藏、最近应用、图标选择和
最小化效果等已接入的偏好继续生效。`show_launcher=false` 隐藏 Dock 中的应用入口，
顶部栏和快捷键仍可打开应用面板。

Dock 悬停放大（`magnification` / `magnification_scale`）、应用启动弹跳
（`animate_opening_applications`）和自动隐藏已接入实际动画。桌面偏好提供放大开关、
100%–200% 比例滑块与启动弹跳开关，自动保存并应用；旧配置相同字段继续生效。
减少动态效果优先于这些装饰动画。启动弹跳只表示启动请求，并不推断客户端就绪状态。
动画在稳定的 Dock 画布内绘制，预留放大与弹跳空间；工作区保留尺寸、截图避让与静止托盘一致，
不随装饰位移反复改变。

最小化／还原复用合成器既有 Genie 450ms、Scale 250ms 轨迹，Shell 登记图标目标和减少动态策略。
Big Sur 静态分析中的 500ms 参考与当前 Genie 时长有区别。悬停、启动弹跳和自动隐藏的
曲线、时长与位移是 Clarion 的工程调校值，不能称为已恢复的 Apple 动画常量。
Downloads 堆栈（`show_downloads`）和顶部栏自动隐藏（`bar_auto_hide`）仍未迁移，
原有值随偏好文件保留，当前版本不显示暗示这两项交互已经实现的开关。
这些限制不影响合成器自身的开窗和平铺动画。

## Dock 几何、溢出与重排

托盘静止长度不超过输出主轴的 80%（同时保留 16px 屏幕边距）；放不下时图标在 64–24px
之间二分缩小，悬停放大允许临时越过该上限。24px 仍放不下时，超出容量的应用折叠进末尾的
“更多”磁贴（圆角矩形内显示省略号，图标不小于 32px 时角标显示折叠数量），省略号磁贴与普通
应用图标同尺寸，数量角标的位置和尺寸随磁贴等比缩放，悬停时与磁贴作为一个整体放大。点击
弹出这些应用的图标网格，网格使用当前磁贴的实际尺寸（含悬停放大），其中右键仍打开单个
应用的 Dock 菜单。图标到托盘四边的间距相等，运行指示点位于
下方边带的中心；行距、端部间距和托盘圆角都随图标尺寸缩放，48px 图标时分别为
12、14、20px，主轴两端间距与横轴间距保持接近，不刻意缩小。

固定应用可以在 Dock 上拖拽重排：按下后主轴移动超过 4px 进入拖拽，其余图标让出空位，
松手把新顺序写入 `dock_order` 偏好（只记录固定应用，未知与重复条目会被过滤，取消固定会
移除其顺序项）。运行中和最近使用的应用不参与重排，拖拽重排不会触发应用启动。
分隔线所在边界额外增加 12–18px 的间距，普通图标之间的行距保持不变；分隔线厚度为 2px，
并居中于这段加宽后的间隙。
以上几何参数与交互阈值是 Clarion 的工程调校值，不能称为已恢复的 Apple 常量。

## Dock 文件夹与文件投放

Dock 文件夹使用独立的 `dock_folders` 顺序，位于 overflow 磁贴与垃圾桶之间；文件夹磁贴
可以在自己的组内拖动重排。每个文件夹保存路径、显示样式（叠层预览／标准文件夹）、
展开布局（列表／网格／扇形／自动）和排序字段（名称／修改日期／类型／大小，支持升降序）。
叠层预览用最多三个满尺寸、带不同旋转角的类型图标叠放，优先把文件图标放在表面，子
文件夹只填充不足三个文件时的后层；打开文件夹时，Dock 磁贴替换为满尺寸圆角矩形收起
控件，中央为稍大且略高于几何中心的向下箭头，关闭后恢复叠层。目录在后台扫描为最多 256
项的不可变快照，跳过隐藏项，不递归、不跟随目录符号链接；Dock 渲染只使用缓存，不读磁盘。

点击文件夹打开全屏透明面板。列表和网格使用现有弹窗轮廓与三角箭头；扇形从文件夹磁贴
沿贴靠边的反方向展开，以等间距、均匀变化的倾角排成柔和圆弧，并用约 420ms 的回弹缓动
弹性散开；滚轮移动可见窗口形成展开／收缩效果；最外侧使用圆形图标按钮在文件管理器中
打开当前目录；进入子文件夹后，同一按钮换为返回箭头并执行返回。从扇形拖出文件时，拖拽
预览直接使用与 Dock 和桌面相同的文件图标，略带透明地悬在指针旁，不再套自定义文字底板。
图标与文件名标签
共用同一个旋转角，标签中心相对图标的偏移也一起旋转，因此两者始终是一个刚体；底部扇形
最大倾角约 18°，外侧不再压缩间距，而是保持均匀步进，靠末端透明度渐隐的叠加图标形成
收敛；叠加图标保持最后一张可见卡片的切线角度。扇形不绘制矩形底板；内容在可见窗口外端
未完全展开时，外侧使用最多三个与内容图标同尺寸的叠加图标，越远越淡直至消失；叠加图标、
较大的圆形磨砂操作按钮及其侧面文字标签
都沿末端切线排列，按钮图标和标签使用同一旋转角并作为整体避让输出边缘。文件名标签使用约
25% 不透明度的磨砂背景、圆角矩形（非胶囊）、更大内边距和单行省略，标签宽度固定。
左右侧 Dock 从点击的文件夹磁贴位置开始展开：图标先水平向屏幕内部伸出，再按较浅的二次
曲线向上弯曲，弯曲方向朝屏幕而不是贴向 Dock。最靠近磁贴的图标保持正常直立角度，向外
沿曲线逐渐倾斜到约 18°，不会在起始位置突然翻转 90°；文件名标签与图标作为同一张卡片，
从图标下方开始随图标一起逐渐倾斜和上扬，并共用同一个旋转角。标签底色、描边
和文字颜色随明暗主题切换，保证不同背景下的可读性。侧边扇形使用足够容纳旋转后标签的
均匀步进，并为末端按钮预留空间，保证标签不会叠合。靠近 Dock 一侧不再添加额外图标，
折叠方向
由 Dock 磁贴的圆角方形向下箭头控件表示。三者都不添加全屏遮罩或整屏模糊，Dock 由下层
surface 完整透出，不需要挖洞。扇形显式声明空的模糊区域，避免 `None` 回退到全屏 input
region 造成整屏模糊。长名称统一单行省略。文件夹配置菜单使用窄幅纵向选项列表，勾选在左，
文字颜色统一，名称、显示、布局、排序、方向和操作组之间用细分隔线分开。子文件夹单击在
弹窗内进入，右键或顶部按钮交给文件管理器；文件单击用默认应用打开。

文件夹条目可以拖到兼容的 Dock 应用磁贴，拖动经过时磁贴显示蓝色高亮，由目标应用在本进程
外打开。外部文件拖入 Dock 时，指针经过的应用与普通悬停一样放大并持续跟随，拖放高亮不会
中断这段放大动效。文件夹面板打开时，拖拽目标只发送给该面板所在输出的 Dock 视图，不会
影响其他显示器；Dock 窗口直接收到的拖拽也只更新自己的悬停状态。外部拖入的文件／
文件夹落到应用磁贴时，只有目标应用 `MimeType` 全部支持才通过 `gio launch <desktop> <files…>`
打开；任何一项不支持就完全不动。Dock 空白处的单目录拖放会固定为文件夹，文件夹组末尾
显示与落点一致的占位槽，不再给整条 Dock 描边；垃圾桶和应用磁贴会消费拖放，避免误固定。
移除文件夹只修改偏好，不删除或移动原目录。
本轮仍不接入 Downloads 堆栈（`show_downloads`）和顶部栏自动隐藏（`bar_auto_hide`）。

## 构建与部署

```sh
cargo build --locked --release -p clarion -p clarion-settings -p clarion-shell
python3 scripts/install-shell.py --check-only
python3 scripts/install-shell.py --binary target/release/clarion-shell
```

仅发布 Rust 可执行文件、命令入口和 `clarion-shell/assets/icons` 中的开放许可资源。
不依赖 Flutter SDK、Flutter bundle、Google Material Shell，也不包含提取的私有系统图形。
图标许可文件随产物安装；中文字体仍由系统 fontconfig 提供。

用户安装器先验证输入，再复制到不可变版本目录并核验 SHA256，最后切换单个 `current`
符号链接。本次事务备份入口，最终步骤失败会恢复；原生版本和个人配置按各自生命周期管理。
安装动作不启用、启动或重启服务。正式迁移会在验收后替换运行进程并清理已托管的退役 Flutter 运行时，不保留旧界面切换或可运行 fallback。统一桌面部署须将
合成器、设置中心、Shell 二进制和图标一起放入同一版本后再统一切换。

RPM、DEB、Nix 与 `scripts/install-session.sh` 安装原生 Shell、图标、命令和服务文件，
不安装独立 `clarion-launcher` 可执行文件。`install-session.sh` 支持 `DESTDIR` 暂存验收；
发行包构建与物理桌面重新登录仍属于各自独立验证。

服务继续使用 `Type=notify`，顺序为
`clarion.service → graphical-session.target → clarion-shell.service → xdg-desktop-autostart.target`。
READY 对应本次进程首帧。详见[服务顺序](shell-startup-order.md)。

## 隔离验收

```sh
python3 -m unittest scripts/test_identity_compat.py scripts/test_packaging_sources.py
python3 scripts/test-native-shell.py \
  --clarion-bin target/debug/clarion --shell-bin target/debug/clarion-shell \
  --artifacts /tmp/clarion-native-shell-evidence --capture
```

打包测试只操作临时目录与替身二进制，检查资源闭包、兼容入口、安装前拒绝、版本保留和失败回滚。
原生 smoke 使用私有 HOME/XDG 路径、私有 D-Bus 和自有嵌套 winit 合成器；只有该合成器
获得父 Wayland 地址。所有 Shell 命令和截图限定在嵌套 socket，不能读取父会话剪贴板。
它检查首帧 READY、栏和面板的真实层级、面板关闭、共进程应用入口、重复实例和预览隔离。
报告、日志和可选 `grim` 读回截图写入指定验收目录，子进程结束后回收。

嵌套读回截图不证明父显示器持续呈现，也不覆盖物理 HDR、多屏热插拔、硬件手势或桌面文件操作。
旧 Flutter/独立 Apps 的验收记录仅属于历史实现，不能作为当前 GPUI Shell 的通过证据。

## Big Sur 顶栏与 Dock

各组件的几何、Launchpad 与真实 Dock 的点击穿透、通知卡片和视觉证据边界见
[GPUI Big Sur 组件布局](gpui-bigsur-components.md)。

顶栏和 Dock 以真实 macOS 11.7.2（20G1020）的本地静态分析为依据，保留 Clarion 品牌；
Rust/GPUI 界面不提供全局应用菜单或调度中心入口。视觉参照见 [Apple 官方 Big Sur 介绍](https://www.apple.com/newsroom/2020/06/apple-introduces-macos-big-sur-with-a-beautiful-new-design/)。
顶栏默认采用 24pt 分支：SkyLight `default_menu_bar_rect` 的 `0x184c6374c..0x184c6376c`
同时保留 22/24 两分支，因此24不是所有系统状态的统一常量。
菜单默认字号13pt来自 `menuBarFontOfSize:0` 调用链与 UIFoundation 表项 `0x7fff8041b680`。
Dock 运行标记依据 `DOCKIndicatorLayer updateIndicatorForSize:` 的 `0x10001f064..0x10001f07c`：
tile尺寸小于33时直径3，否则4；圆角半径为直径的一半。
本机使用私有字体 family `Clarion Big Sur Text` 与 `PingFang SC`；前者由同版本SFNS派生
四个静态字重，固定合法最小光学轴opsz17，13pt仍是UI字号。字体仅在当前用户
`~/.local/share/fonts/clarion-bigsur-text/`、`clarion-bigsur/` 注册，不随公开源码或安装包分发；缺失时回退到系统可用字体。
固定tint、圆角和模糊等视觉值仍是工程选择，尚待同缩放、壁纸及色彩条件的实机像素基准核对，不能宣称全部像素已验证。
桌面已接入 Super+A、Super+O/Down、Super+Backspace、Super+Shift+N、Super+I/Y；
Quick Look支持有大小与解码预算限制的PNG/JPEG和UTF-8文本。Dock 动画与尚未迁移的交互边界见上文。
