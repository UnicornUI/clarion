# Clarion 开发说明

## 项目结构

Clarion 是 Rust 写的 Wayland compositor + 独立的 macOS 风格桌面 Shell。根包 `clarion`
是合成器（Vulkan/GL/pixman 渲染、DRM/KMS、udev、winit 嵌套后端、HDR/sRGB），
`clarion-shell` 是桌面壳（顶栏、Dock、面板、启动台、通知），两者通过 `clarion-ipc`
通信。整体边界见 [ARCHITECTURE.md](ARCHITECTURE.md)，以该文档为准。

workspace 布局：只有产出二进制的 `clarion`（根包）、`clarion-shell`、`clarion-settings`、
`clarion-visual-tests` 留在根目录；其余库 crate（`clarion-core`、`clarion-motion`、
`clarion-timing`、`clarion-scene`、`clarion-config`、`clarion-preferences`、`clarion-ipc`、
`clarion-settings-core`、`clarion-launcher` 及查找库）都在 `crates/` 下。

`third_party/` 下有 Smithay 的 vendored fork（被 workspace `exclude`，通过根
`Cargo.toml` 的 `[patch]` 生效），以及 GPUI 的 patch 记录（`third_party/gpui`，
不含源码，见下节）。规模按 2026-12-13 实测（只算 `src/`）：

- `third_party/smithay`：Smithay（Wayland compositor 库）。vendor 树的上游基线是
  git `907cdaa774f9d7d62a2767a4de98bd4c6780df12`（2026-12-22，与
  `docs/wiki/Development:-Upstream-Sync.md` 一致）；相对该基线只有 **8 个文件
  +326/−24**，就是 `third_party/smithay/clarion-smithay.patch` 记录的那份本地修改
  （HDR/颜色同帧提交、延迟渲染重试、buffer age、seat 交接暂停）。升级原则是「按上游
  diff 逐块搬」，不要整包替换；**量 diff 必须拿 `907cdaa7` 做基线**，更早的 rev
  （`2bfaac35`、`2923f22`、`4cf0b62`）会把上游自己的改动算成本地补丁。
  `Cargo.toml` 里的 `rev = "907cdaa774f9d7d62a2767a4de98bd4c6780df12"` 与 vendor 基线一致，
  `[patch]` 同时覆盖 `smithay` 与 `smithay-drm-extras`，两个 crate 都取自
  `third_party/smithay`（旧记录里 `2923f224` 与 vendor 错位的问题因此消失）。

## GPUI 依赖（2026-12-09 起）

Shell/Settings 不再 vendoring GPUI，也不长期依赖 fork：

- 固定 upstream `zed-industries/gpui` 的 rev 记在 `third_party/gpui/BASE`
  （当前 `941d56ef9da5ae21a2b4b3fb03d7d41d0e530c7f`，上游 main，2026-12-30；crates.io 最新发布仍是 v0.3.0）。
- 未合并到上游的改动以 `third_party/gpui/*.patch` 保存；`python3 scripts/prepare-gpui.py`
  把 upstream 快照（下载或 `--source`）解到 gitignored 的 `.gpui-src/` 并应用补丁。
  workspace 的 `gpui` / `gpui_platform` 是到 `.gpui-src` 的 path 依赖，所以**首次
  clone 或改 `BASE` 后必须先跑这个脚本**。
- fork <https://github.com/UnicornUI/gpui> 只用来提 PR：每个 `feat/*` 分支对应一个
  patch，`main` 跟随上游，不承载长期下游代码。PR 合入后删除对应 patch、提升 `BASE`
  的 rev，再 `--force` 重建。细节见 `docs/gpui-fork.md`。
- 最新 main 的字体依赖是 Git 版 `zed-font-kit 0.14.1-zed`
  （`94b0f281…`）；GPUI 已移除 screen-capture，`zed-scap` 不再参与构建。
  旧的 published-deps 补丁仍不需要恢复。
- `0008-cap-dispatcher-workers.patch` 将 GPUI 后台 dispatcher 的 worker 上限设为 8
  （旧行为），避免 32 核机器启动时创建 32 个 `Worker-*` 线程。
- Shell/Settings 必须启用 GPUI 的 `image` feature。GPUI 在 `default-features = false`
  时 `DefaultImageDecoder` 不解码任何 raster，所有 `Image::from_bytes(PNG)` 和
  `img(path)` 的位图都会空白（顶栏部分图标、Dock 文件夹、Spotlight 照片）；该 feature
  同时启用 `resvg/raster-images`，icon theme 里的内嵌 PNG/JPEG/GIF/WebP 才能画出来。
  Clarion 的 Shell/Settings 不再直接依赖 resvg；合成器（无 GPUI）仍用同版本
  `resvg 0.51` 画台前调度图标，所以 workspace 只保留一份 `resvg/usvg`。
- 旧的 0.2.2 fork 补丁清单在 `docs/gpui-0.2.2-fork-patches.md`，仅作历史参考。
- 新增 GPUI 能力时优先找上游实现；确实缺失的写成通用平台 API，并同步 patch、fork
  分支和 `docs/gpui-fork.md`。每次提升 `BASE` 前必须按
  `docs/gpui-upgrade-checklist.md` 重新回答三个问题（上游实现是否更优、是否用了
  GPUI 内建统一路径、旧缓存是否仍有必要），并把结论写回该文件。

## crates/ 共享查找库（2026-12-04 开始落地）

仓库根的 `crates/*` 是 workspace 成员，放不依赖 GPUI/Wayland/合成器状态的桌面查找库：

- `clarion-xdg`：XDG data/config/state 目录、`user-dirs.dirs` 安全解析、有界读、原子写、ini 编辑，以及带 schema/algorithm/source stamp 的缓存信封。
- `clarion-file-meta`：路径 MIME、`user.xdg.tags`、freedesktop 缩略图查找（`Thumb::MTime` 校验）。
- `clarion-theme`：GTK/KDE 主题选择与写回、`index.theme` 图标解析（`Spec`/`Desktop` 两种策略）、cursor 主题搜索/继承。图标查找优先复用各主题目录中的 GTK `icon-theme.cache`（mmap/零拷贝），缓存缺失、过期或损坏时回退目录扫描；不再生成 Clarion 自己的 current.bin 索引。
- `clarion-app-catalog`：已安装应用模型、Open With、`entry` Desktop Entry 解析模块、`identity` 窗口/最近文档/Flatpak 身份匹配、catalog 逐文件 stamp 缓存（含确定性负结果）、`recent` 最近文档模块；不保存当前主题的 `icon_path`。
- `clarion-system-info`：`SystemFacts`，shell 与 settings 共用；`collect` 不启动进程，`collect_with_probes` 才跑 `lspci`。
- `clarion-preferences::wallpaper`：`wallpaper.json` 的唯一读写入口（当前壁纸/历史，保留未知字段）。
- `clarion-residency`：只释放加载器列出的只读文件映射程序代码（`dl_iterate_phdr` + `/proc/self/pagemap` 确认无私有页，再用 `MADV_DONTNEED` 丢本进程映射，保留 page cache）；字体、数据映射和可写段不碰。Shell/Settings 启动 8s、再 52s、之后每 10 分钟调用一次。

约定：新查找逻辑先判断是否属于这些 crate；UI 只保留呈现/策略。缓存是派生数据，
校验失败一律重建；source stamp 必须在解析前捕获，不能写盘前重新 stat 覆盖。
`clarion-xdg::cache::CachePolicy` 在 debug 默认关闭，`CLARION_CACHE=on` 可显式开启；
测试默认使用明确的临时目录。`clarion-file-search` 仍留在 launcher（规划允许不单独成 crate）；其余迁移状态见 `docs/lookup-crates-plan.md`。

## 开发与验证流程

Shell 改动后的验证顺序（release 成功后才安装）：

```sh
python3 scripts/prepare-gpui.py   # 首次 clone，或 third_party/gpui/BASE 变化后
cargo test --locked -p clarion-shell
cargo build --locked --release -p clarion-shell
python3 scripts/install-shell.py --binary target/release/clarion-shell
sha256sum ~/.local/lib/clarion-shell/current/bin/clarion-shell
```

安装后由用户手动 `systemctl --user restart clarion-shell` 验证。合成器改动用
`cargo build --locked`（整个 workspace）确认。

约定：

- 不运行 `cargo fmt`（仓库有自己的 `rustfmt.toml`，格式化会让 diff 失控）。
- 不在未获明确指示时 commit / push。
- **文档与代码一起改**：`third_party/` 的记录（`CLARION_PATCHES.md` / `README.realand.txt` /
  `clarion-*.patch`）、`Cargo.toml` 的 `[patch]` 与 `rev`、以及上面的 third_party 段由
  `python3 -m pytest -q scripts/test_vendor_records.py` 交叉核对（fork 的基线版本、上游 rev、
  patch 涉及的文件是否还在）。改其中任一处先跑它；它失败就说明记录已经落后于代码。
- 全量测试基线：`clarion-shell` **534 passed / 2 ignored**（2026-12-16 实测；工作区 `cargo test --locked --workspace` 全量通过（top-level lib 1303 passed / 198 ignored）；台前调度窗口组测试已换成 workspace rail 测试）。已知顺序相关 flake：
  `view::dock_folder_tests::dragging_a_file_over_an_open_folder_magnifies_the_app_under_it`
  在整套并行跑时失败、单独运行通过，未改动的基线同样复现，不要当成新回归。
- clippy 有既有基线警告（bin 5 条），不要新增；不要为了消警告去改无关代码。

## Shell 代码地图

- `clarion-shell/src/services/`：统一服务 runtime（`runtime.rs`，2 个
  `clarion-svc-*` worker）、actor 契约（`actor.rs` 的 `next_wake`）和系统状态
  actor（`system/` 下的 clock/backlight/audio/power/network/bluetooth/mpris/
  resources/trash/facts）。系统状态只通过 `SystemUpdate`/`SystemCommand` 进出；不要再恢复
  `backend::system_worker` 或周期性调用 `wpctl`/`pactl`/`nmcli`/`bluetoothctl`/
  `playerctl`/`brightnessctl`。新增领域时在 `system/mod.rs` 路由并让 Host 的
  `apply_system_update` 处理补丁。阻塞客户端库保留命名线程
  （`clarion-clipboard`、`clarion-audio-*`、`clarion-backlight`）。
  `network` / `bluetooth` actor 用 `next_wake_when_active` 按 UI 需求休眠：初始读一次
  快照后停在命令通道，`Host::sync_system_interest` 只在 `Panel::Controls` 打开时把
  `network` interest 置为 true，关闭后置回 false；`mpris` 因顶栏正在播放芯片始终
  interest=true（控制中心打开不改变它），`clock` / `audio` / `power` / `backlight` /
  `trash` 常驻（顶栏、按键 OSD、Dock 废纸篓图标）。`resources` actor 每 1.5s 读
  `/proc/stat`、`/proc/meminfo`、load/uptime/cpufreq/hwmon，GPU 每 ≥3s 优先走
  `nvidia-smi`（后台 `unblock` 线程）或 DRM sysfs；结果经 `SystemUpdate::Resources`
  进入 `SystemSnapshot.resources`，带 40 个样本的 CPU/内存/GPU 历史；
  `shell_commands` 的 `state` 也包含 `resources`（含 `disks` 与 `top_apps`）；actor
  另外每 15s 用 `/proc/mounts` + `statvfs` 读取最多 4 个本地文件系统，每 3s 聚合
  `/proc/<pid>/stat` 的进程 tick/RSS 得到前 5 个应用。
  `mpris` 对空/空白 `xesam:title` 用 `xesam:url` 兜底：本地文件取去掉扩展名的文件名，
  http(s)/rtsp 等取站点 host（不展示 URL path/query）；仍取不到名字时保持原先隐藏
  媒体的行为。
- `clarion-shell/src/bin/clarion-shell-msg.rs`：原生 Rust 命令客户端（随
  `clarion-shell` 包构建，安装器复制同目录的 `clarion-shell-msg`）。保留旧 Python 客户端的
  裸行协议、`--json`/未指定命令默认 `spotlight`、legacy `realand-shell.sock` 回退和
  `ok` 静默确认；`--help` 只描述用法，命令目录仍由 Shell 的 `shell_commands.rs` 生成。
- `clarion-shell/src/shell_commands.rs`：命令 socket 的单一命令目录、参数解析与 JSON
  视图（`commands`、`state`、`views`、`watchdog`、`config get/set`、
  `volume`/`brightness`/`media`/`power`/`trash`/`facts`；旧面板命令、
  `diagnostics`/`frames`/`views`/`memory`/`watchdog` 别名兼容保留）。`config`
  走 `Preferences` JSON pointer 与 `apply_patch` 校验，`wallpaper_dir` 也是可补丁字段。
  需要 UI/系统服务的
  查询和动作经 `backend::Event::ShellCommand` 交给 `app/commands.rs` 的
  `Host::shell_command`，错误统一为 `{"ok":false,"error":{code,message}}`。不要在
  Python CLI 或 backend 再维护第二份命令表，也不要恢复旧 `system_worker`。
- `clarion-shell/src/app.rs`：`Host`（唯一状态机）、`Action`（所有输入的入口）、
  `Panel`（面板种类）、`Host::open()/close()`、面板窗口的创建与输出选择。
- 顶栏媒体/资源组件：媒体芯片在左侧（应用名之后、flex spacer 之前），仅在
  `SystemSnapshot.media` 存在时显示：整体是占满 bar 高度的半透明胶囊（`h_full`，
  `fg.opacity(0.08)`，hover 0.16；不再有上下外边距），左右内边距取
  `inset = (bar_height - art_size) / 2`、间距约 10px，使较小的圆形封面
  （`22 * scale`，clamp 16–26px）与胶囊左端圆弧同心对齐；内含两行截断标题/艺术家
  （最大宽度 `width * 0.11`，clamp 64–128px）与铺满尾部槽位的律动波形。波形不能靠
  逐帧 `notify` 子视图实现：GPUI 会把祖先 `ShellView` 一起标脏，60fps 重绘整条 bar
  实测约 59% CPU；现在播放态用 11 / 40 根 SVG 竖条（1:8 比例，3px 宽条 + 约 4px 间隙）+
  `TimedTransformation`（`Easing::EaseInOut`、`alternate`、`with_max_fps(30)`），
  由 scene 的同步时钟直接更新 GPU sprite、只重呈现场景而不重绘视图（`cfg!(test)`
  与暂停/reduce-motion 走静态 `WAVE_REST` 高度）。波形根节点直接撑满尾部槽位
  （宽度按悬停按钮 `2 * button + primary + 2 * gap` 计），hover 时同一尾槽切换为
  上一首/播放暂停/下一首按钮（间距约 `4 * scale`，点击阻止冒泡，不触发卡片）。
  点击打开 420×230 媒体卡片：封面右侧的信息列保持两行——标题/艺术家一行、操作按钮
  单独一行；标题、艺术家和按钮行都在列内水平居中（按钮间距 14px，不再显示
  「正在播放/已暂停」文字）。中间是整行进度/时间条，波形通过 flex spacer 贴在卡片
  最底部并铺满宽度。
  资源芯片在右侧状态区（tray 之后、剪贴板之前），始终显示 CPU / MEM / GPU 三组
  细环（尺寸为 bar glyph × 1.25，clamp 18–30px，默认约 28px；线宽 3.4px；track 用
  `fg.opacity(0.24)` 保证低占用时仍可辨认）
  + 两行 11 / 13.5px 文本列（标签在上、百分比在下，固定 44px 列宽；`view/resources.rs`；
  GPU 读取失败显示 `—`），
  点击打开 420×760 可滚动资源卡片：沿用 Mandara 的信息架构并改成 Clarion 卡片配色——
  系统头（hostname/kernel + uptime pill）、CPU/内存大号百分比 + 细节 + sparkline、
  图形处理器卡片（负载/sparkline/显存 meter/温度）、CPU/GPU 温度格、存储列表
  （mount · fstype / 用量 / 百分比 / meter）、最耗资源的应用（字母头像、CPU meter、
  CPU%/RSS）。弹窗内容区 pt16/px18/pb24，内部卡片 padding 16；媒体卡片不再套
  `control_card`（直接画在弹窗表面），媒体芯片文本 13/10.5px、卡片波形高 40px。
  两个面板 manifest id 为 `media` / `resources`，均在 `PanelZone::Bar`、`PanelView::Popup`，
  沿用 Battery/Controls 的模态圆角卡片样式。顶栏带弹窗的组件（媒体/资源/tray/电池/
  控制中心）都用 `BarAnchor` 记录组件自身中心 x 传给 `AnchoredPanel`，弹窗居中对齐
  组件中心，只在贴近输出左右边缘时由 `placement` 夹到屏幕内。
- `clarion-shell/src/panel_registry.rs`：内置面板注册表与 manifest（稳定 id、zone、
  惰性 `PanelView` 类别、普通窗口角色、`PanelOpenEffects`、运行时 `enabled`）。
  `Host` 持有 `PanelRegistry`，`Host::open` 在副作用和创建窗口/`ShellView` 之前检查
  enabled；`Host::set_panel_enabled` 是后续加载开关的运行时入口，本轮不持久化也不暴露
  设置 UI/IPC。`ViewState::panel_manifest` 供 `view.rs` 做顶层分发，具体内容渲染仍在
  `view.rs`，布局仍在 `app/panels.rs`，关闭动画和命令映射保持原处。新增面板必须补
  `Panel::manifest_id`、manifest 注册与测试；manifest 是面板类型级而非按输出，按输出
  单独启用/禁用尚未实现。
- `clarion-shell/src/app/panels.rs`：每个面板的 `placement()`（尺寸、锚点、arrow、
  frost 轮廓）。弹窗宽度/高度、边缘收拢都在这里。
- `clarion-shell/src/view.rs`：`ShellView` 渲染各 `Surface`（`Bar`、`Dock`、`Panel`、
  `Toast`、`DockEdge`）；顶栏、托盘、媒体/资源芯片、时钟、状态按钮、面板玻璃区域；
  媒体/资源卡片分别在同目录 `view/media.rs`、`view/resources.rs`。托盘最多折叠显示 `TRAY_BAR_SLOTS`（6）个非 Passive 项：超出时在托盘组左侧画一个
  放大的单箭头（`tray-overflow`），折叠时朝右、展开后朝左（`TrayFold` 的 `Motion` 动画，箭头随进度旋转），点它把全部图标直接铺开在
  栏内（`Host.tray_expanded`，不弹面板），再点收回；折叠时只画前 5 个。
- `clarion-shell/src/view/macos_dock.rs`：Dock 几何、magnifier、拖拽重排、文件夹
  tile、Dock 弹窗（溢出、右键菜单、启动台入口）。Dock 弹窗（应用右键、废纸篓、溢出、
  文件夹、文件夹配置）锚定在**实时图标矩形**上：Dock 每帧把目标槽位（含 magnifier 的
  `lift` 与 reveal `slide`）写进 `ViewState::dock_anchor`，Panel 据此重算 popup/arrow/
  frost/zoom；Dock 主轴端部间距 `end_gap` 只比侧轴 `cross_clearance` 大 3px（48px
  图标为 19px），不要再恢复成 +6px 的大差值。弹窗打开的瞬间 Dock 把目标槽位 snap 到最大（Host 同时先写入同一份 max
  anchor），打开期间保持最大（真实拖拽目标优先），所以菜单不会在弹出后再被“拽”大。
  Dock 右键菜单、文件夹列表/网格和溢出抽屉的外圆角统一走
  `DOCK_MENU_RADIUS`（与 `DESKTOP_MENU_RADIUS` 同源，24px），外层内边距统一
  `DOCK_MENU_PAD` / `DOCK_MENU_PAD_Y`（横向 7px、纵向 10px；桌面右键菜单的
  `DESKTOP_MENU_PADDING` / `DESKTOP_MENU_PADDING_Y` 同值）；溢出抽屉的 placement
  宽按 `2 * DOCK_MENU_PAD`、高按 `2 * DOCK_MENU_PAD_Y` 计算，不能再硬编码旧内边距。
  hover 高亮行四边内缩 10px（行左右 margin 3px + 行内 padding 9px，内容 x 仍为
  19px），行圆角取 `24 - 10 = 14px`，这样高亮矩形与外框圆角同心且不会过大；
  桌面菜单的 `DESKTOP_MENU_ROW_RADIUS` 同样按 10px 计算。Dock hover 窗口预览的
  外层四周统一使用 `DOCK_MENU_PAD`（不是纵向 `DOCK_MENU_PAD_Y`），内卡片圆角取
  `DOCK_CARD_RADIUS = DOCK_MENU_RADIUS - DOCK_MENU_PAD`，缩略图再减去卡片内边距
  与边框，右侧操作按钮用 `DOCK_CARD_ACTION_RADIUS = DOCK_CARD_RADIUS - DOCK_CARD_PAD
  - DOCK_CARD_BORDER`，三者与外框同心。
  底部箭头不放在卡片中心：点击菜单用 `DOCK_POPUP_ARROW_INSET`（96px）从前缘定位，
  卡片贴到输出边缘时箭头随卡片滑动；`popup_shape` 的 tail 基座用三次贝塞尔切向接入
  卡片底边，避免原来的直角台阶。hover 预览仍居中。
  文件夹收回与文件夹动画同帧开始：`⌄` 控件先缩小淡出（同时释放 magnifier pin，slot
  回到正常尺寸），关闭进度约 60% 后文件夹图标再从 0.72 缩放/淡入回 1；网格/列表的弹窗
  同时收缩到 tile 中心消失，而不是停在固定小方块。Dock 与弹层共用 `folder_close` 的起始
  时刻和扇形/网格各自的关闭时长。弹窗打开后的短暂窗口和 `animating` 期间会持续请求动画帧。
- `clarion-shell/src/view/dock_folder.rs`：文件夹扇形（独立的全屏 panel 窗口，
  `Panel::DockFolder`），卡片布局、层叠、收回动画、磨砂区域。开合用 `fan_open_progress` /
  `fan_close_progress` 的曲线，落位不是把最终坐标线性插值（那只会缩小一个刚性副本），而是
  `fan_fold` 把进度拆成「角度收束」和「半径收束」两个参数（`open^0.72` 与 `open^1.55`，
  角度先收、半径后收），再由 `folded_point` 在极坐标里折回 tile，卡片角度乘同一个 `spread`，
  于是整片扇形会像收拢的手牌一样形变；Dock 溢出抽屉复用同一套 `fan_fold`/`folded_point`。
  收回与文件夹动画同帧开始：`⌄` 控件按同一时间轴缩小淡出，关闭进度约 60% 后文件夹图标
  从 0.72 缩放并淡入；网格/列表复用同一时间轴和 `folder_popup_close_progress`。
- `clarion-shell/src/dock_motion.rs`：Dock 的所有动画原语（`Motion`、spring、
  排序/让位），`DockViewMotion` 在其上缓存每帧状态。溢出拆分在
  `restrict_overflow`，优先级是：**已打开（pinned 或非 pinned）的应用先占槽、永不折叠** →
  未打开的 pinned（保持原位置，不重排）→ 未打开的 recent（最后挤占，3 → 2 → 1 → 0）。
  也就是说 **recent 挤光之后抽屉才会出现**，抽屉里只放被折叠的未打开 pinned
  （`app::dock_hidden_apps`），被挤掉的 recent 直接不画、不进抽屉。
  抽屉格子用 Dock **静止**图标尺寸（`metrics.icon_size`），不是悬停放大后的槽位尺寸。
  抽屉开合用文件夹扇形那套动画：`fan_open_progress` 的弹簧曲线 + `fan_fold`/`folded_point`
  的折叠（角度先收、半径后收），锚点在 Dock 一侧的边中点，所以是一整片向 tile 收拢而不是整体缩放；
  `cfg!(test)` 或 `reduce_motion` 直接到位。最外层卡片（带指向溢出 tile 的箭头那个盒子）走和固定文件夹弹窗同一套
  `zoom_rect` 缩放：在 `app/panels.rs::overflow_tile_center` 与静止矩形之间插值，内容按该矩形裁剪，
  关闭时用 `folder_popup_close_progress` 折回 tile（`Panel::DockOverflow` 必须在
  `panels::popup_exit_panel` 里、并按 `folder_zoom_out` 取 `FOLDER_POPUP_EXIT` 的退场等待，
  否则 Host 会立刻释放窗口，关闭动画根本来不及画）；溢出 tile 右上角的数量角标
  （`dock-overflow-badge`）由 `DockViewMotion::overflow_badge` 驱动，抽屉打开时淡出、
  收回动画结束（`Host` 释放面板）后再淡入；命中点仍是格子中心，不受入场影响。
- `clarion-shell/src/preferences.rs`：`SurfaceAppearance`（共享透明度/磨砂策略）。
- Dock hover 窗口预览走 DWM 式合成器预览：Shell 只通过 `Request::WindowPreviews`
  发送源窗口 id 和目标矩形（GPUI 的视口与矩形已经是窗口逻辑像素，不要再乘/除
  output scale），合成器在 `ScenePass::WindowPreviews` 直接采样窗口纹理，并按目标矩形
  横纵独立拉伸（DWM 默认行为，不保留源窗口宽高比，窄窗口也铺满固定卡片）。该 pass 位于
  `OverlayLayer` 之前（场景列表是前到后、渲染反向提交），所以预览能覆盖承载它的 Shell
  弹窗；放在 `OverlayLayer` 里会被同一窗口盖住。没有 `WindowThumbnails`/base64 回读或
  静态缩略图缓存：Shell 只发实时矩形，合成器是唯一像素来源。打开动画完成后启用，关闭时
  清空；`RenderTarget::ScreenCapture` 的隐私规则和最小化窗口占位保持不变。
- `Surface::Osd`：音量和亮度的底部居中 OSD。它是独立的 Overlay layer-shell，
  输入 region 为空，圆角胶囊作为 glass region；左侧用 `speaker`/`speaker-muted`/`sun`，
  右侧是主题强调色的量值滑杆。系统快照中音量、静音或亮度变化时显示 1.4s，
  新值会重置计时并复用同一个窗口和入场进度（连续调整不会重新淡入），控制中心滑杆
  会立即触发；亮度/音量硬件键由 system worker 的心跳检测到后触发。
- `clarion-shell/src/view/system_menu.rs`：顶栏最左 Clarion 标记的下拉菜单（关于本机 / 系统设置 /
  最近使用 │ 睡眠 / 重启 / 关机 │ 锁定 / 退出登录）。行表固定，行高与
  `app/panels.rs::system_menu_height()` 同步；图标全部走系统图标主题的 symbolic 变体，
  设置/最近/睡眠沿用已有随包回退，其余行缺失时不画图标（不新增图形资源）。
- `clarion-shell/src/view/about.rs` + `clarion-shell/src/system_info.rs`：关于本机卡片；设备名、
  CPU、内存、系统、内核、磁盘由 `system_info` 在 system worker 启动时读取一次，挂在
  `SystemSnapshot.facts` 上随心跳进入 `ViewState.system`。
- `clarion-shell/src/view/macos_notifications.rs`：通知卡片与通知中心。**默认动作不画成按钮**，
  点卡片本身即触发 `NotificationAction("default")`（服务端即使应用没声明 default 也转发），
  折叠组在卡片右下角悬浮两个圆形按钮：清除（整组 `DismissNotification`）与展开/收起
  （`chevron-down`/`chevron-up`，折叠时角标显示组内数量），所以卡片点击永远是「打开应用」，
  不再兼任折叠开关。
  同时 `Host::focus_app_named` 把已在运行的同名应用 `FocusWindow` 到前台——通知点击发生在
  shell 表面，应用自己发起的激活拿不到合法 serial，所以恢复+聚焦必须由 shell 做。
- `clarion-shell/src/desktop.rs`：桌面图标网格、右键菜单、重命名/新建/移入废纸篓；
  几何与放置规则在 `desktop_layout.rs`（纯逻辑、可单测，不依赖 GPUI）：112×112 格子，
  **行数只由输出高度决定**（不再随文件数增长，否则新增文件会让所有格子移位），列优先、
  从右往左，**允许空格、不自动压实**。每个文件按名字保存自己的格子到
  `~/.config/clarion/desktop-positions.json`（v2：`{version:2,directories:{dir:{name:[column,row]}}}`；
  v1 的纯名字数组在加载时按当前网格压实成格子，首次写入升级为 v2）。没有坐标的新文件
  追加在已定位图标之后，不回头填中间空隙；只有移动/自动整理才写盘。拖拽吸附到目标格子，
  目标格已被占用时把原图标挤到最近的空格（从目标格按扫描顺序找第一个空格；多选整组保持
  相对格子、指针下的图标是锚点）；拖到文件夹图标上仍是移入文件夹。右键「自动整理」清空
  该目录的坐标、恢复目录优先 + 字母序。方向键按格子找该方向上最近的图标（主轴距离优先、
  次轴次之），框选/命中/新建文件夹都用同一套格子。
  右键菜单的「新建」是**二级菜单**：主卡片只有一行父行（`desktop-new`），悬停/点击在右侧
  展开 flyout；它与「打开方式」共用 `Submenu` 枚举和 `submenu_card`，父行的垂直位置由
  `new_item_row_top` 按同一套行/分隔线算术推导（改行序时两处一起改）。flyout 里是
  「新建文件夹…」+ 7 种文本格式（`desktop_new_file.rs`：`.txt`/`.md`/`.json`/`.sh`/
  `.html`/`.css`/`.py`，顺序与 `NewFileKind::ALL` 一致）。点选后复用同一个内联命名格，
  **扩展名固定、只编辑主名**（输入 `笔记.md` 不会变成 `笔记.md.md`）；默认主名 `未命名`
  （重名递增），Enter 后 worker 用 `create_new` 写最小骨架（脚本带 shebang、`.sh`/`.py` 为
  0755，其余 0644），同名不覆盖而是加 ` (2)`。新增格式只需在 `NewFileKind` 加一项、补
  标签/模板，并在 `new_item_id` 里加 id。
  重命名/新建的名字输入是**独立的 Exclusive overlay**（`desktop_editor.rs`，namespace
  `clarion-desktop-editor`）：桌面本身是 `KeyboardInteractivity::OnDemand` 的 Bottom
  layer，拿不到键盘焦点，所以输入框必须像右键菜单一样放在自己的 overlay 窗口里。卡片
  320×56、圆角 16，箭头指向**图标本身**（不是含标签的格子），默认在图标下方、靠近输出
  底部时翻到上方，横向夹在输出内；`on_key_down` 必须对 Enter/Escape 调
  `stop_propagation()`，否则模拟/真实 IME 会把 `\n` 写进单行输入框。桌面实体仍持有
  `rename`/`new_entry` 状态，overlay 只负责输入与焦点，提交/取消回到 `activate`/`cancel`。
  壁纸已移到 `wallpaper_surface.rs`，DesktopView 只绘制图标并保持透明。桌面「更换壁纸…」
  不再调用系统 portal 选择器，而是通过 `OpenSettingsPane("appearance")` 打开设置应用的外观页
  （壁纸库、历史与过渡都在那里）。
  右键菜单支持复制/剪切/粘贴（Shell 内部文件剪贴板，`super-c/x/v`）；动作行带前缀图标，
  图标列始终预留以保证文字对齐，快捷键提示右对齐；菜单内容四周使用相同的内边距
  （桌面临近菜单与 Dock 弹窗共用横向 7px、纵向 10px 的外层内边距，行内边距不变）。
  Dock 文件夹内容的 header/footer 和文件夹配置菜单标题使用 10px 内边距，使文字与
  列表行的 17px 内容起点及圆角边缘对齐。同一套菜单
  也用于 Dock 固定目录弹窗里的条目（`entry_contents`），复制/剪切可作用于桌面目录外的
  路径；粘贴目标是文件夹或文件所在目录，完成后延迟刷新 Dock 文件夹扫描。
  「打开方式」在文件有匹配应用时是二级菜单（同一个全屏 overlay 内向右/向左展开，磨砂区域
  随两张卡片一起上报），直接列出 catalog 里声明了该 MIME 的应用并可直接启动；末尾的
  「其他应用…」打开公用应用选择器（`view/app_chooser.rs`），高度/圆角沿用 Spotlight、
  宽度收窄（`APP_CHOOSER_WIDTH`），列表独立滚动，键盘模型与 Spotlight 相同
  （↑/↓、Ctrl-J/K、Ctrl-N/P、Enter），列出**全部已安装应用**；原文件名位置改为低调的
  可搜索输入框（`ShellView.query` 按应用名过滤，无结果时显示提示）。没有匹配应用时该行
  仍是直接打开这个选择器的普通命令。
  选择器标题栏的左右按钮中心都落在对应外圆角的 45° 对角线上，并共享同一条水平中心线；
  设置应用的“选择应用打开”标题栏遵循同一规则。
  文件拖拽走原生 DnD：可拖到其它应用，从外部拖入则复制到桌面或指针下的文件夹；桌面内部
  拖拽只改格子、不改 `entries` 的默认排序。桌面位置文件刻意不在桌面目录内，旧的
  `desktop-layout.json` 永不改写。已知限制：格子放满后挤出的图标会重叠（不滚动、不分页），
  位置按目录共享、不按显示器分别保存。
  快速查看（`super-y` 与右键「快速查看」）交给 GNOME Sushi（`backend::Command::PreviewFile`
  启动 `org.gnome.NautilusPreviewer.desktop`），shell 不再画自己的大预览面板；打开或预览
  失败通过 `notify-send` 走系统通知，只有通知本身不可用才回退到 shell 的错误横幅。
- `clarion-shell/src/wallpaper_surface.rs`：壳进程内的轻量壁纸层。使用独立 Wayland 连接，
  为每个输出建 Background layer 的 `wl_shm` surface，输入 region 为空；图片解码后
  写入输出尺寸 buffer，提交后不保留像素。DesktopView 在 Bottom layer 且背景透明，
  所以图标仍在壁纸上；静态时只保留一张输出尺寸 buffer。合成器 advertise
  `wp_alpha_modifier_v1` 时，`Fade`（含随机选中的淡入）使用输出上方一个常驻映射的
  透明 overlay surface：空闲挂 1×1 透明 shm buffer（layer-shell unmap 后必须重新
  initial configure，不能再挂 buffer，因此不要 detach 到无 buffer），过渡时 overlay
  挂新图并以 alpha multiplier 0→1 淡入，base 保留旧图到结束再换新；逐帧只提交
  alpha/damage，不做全屏 CPU 像素合成。所有输出的新图先全部解码，再用同一 `started`
  时刻开始动画，避免大图解码阻塞使先启动的屏幕跳过淡入。分数缩放使用 `wp_viewporter`
  + `wp_fractional_scale_v1`：viewport destination 始终等于逻辑尺寸，buffer 按
  preferred_scale/120 解码（无 viewport 时才退回 wl_output 整数 scale）；scale 与
  preferred_scale 事件只更新状态、等 layer-shell configure 重绘，configure 时先用
  viewport 把旧 buffer 拉伸到新逻辑尺寸，避免缩放窗口期只覆盖部分屏幕。其他过渡
  （wipe/滑动/grow）或对方合成器不支持 alpha-modifier 时仍走 CPU `compose_frame`，
  首次启动从黑色过渡；CPU 过渡复用 `Transition.frame` 输出缓冲，不每帧分配整屏 Vec。
  `WallpaperSurface::ready()` 只在所有输出都提交了
  非过渡帧后才为真；Bar/Dock 必须等这个状态。合成器的 reduced-motion 初始化在输出
  建立时发送，不能放到 Host Ready 的首个 Dock 帧之后，否则会多一次全屏重绘。
- `clarion-shell/src/desktop_icons.rs`：随包 PNG 图标（含 PNG 旋转）；`assets/icons/` 是
  随包图标，新增图标要在 `assets/icons/README.md` 补授权说明。
- `clarion-shell/src/icons.rs`：全 Shell 的图标主题入口。主题选择（GTK/KDE 设置、
  `set_dark` 切明暗变体）、freedesktop 名称解析（`resolve`，按主题缓存）、随包回退
  （`asset`/`asset_svg`/`symbolic`）、GPUI `SvgRenderer` 光栅化与 PNG 缓存
  （`artwork`，以及返回主题路径的 `trash`）以及主题目录探测都在这里；新图标来源应走这套 API。
  Shell 启动时从 `App::svg_renderer()` 调 `set_svg_renderer` 注入唯一 renderer；
  纯函数/测试在注入前使用同一个 `SvgRenderer` 的 `NoopTextSystem` 回退，不再自己
  链接 resvg。
  内存缓存统一走 `image_cache::ByteCache`（字节预算 + 条目上限 + LRU）；淘汰出的
  `Image`（file_icons）/`RenderImage`（icons 的 Dock）在 `ShellView::render` 交还
  GPUI 释放。
  Dock 图标走 `dock_image(path, physical_px)`：SVG 用 GPUI `SvgRenderer` 直接生成
  `RenderImage`、位图用 Lanczos3 预缩放后解码；中间 PNG 不再常驻，避免同一图标同时
  保留编码与解码两份。Dock 的 trash 也返回主题路径并走这条路径，不再维护独立的
  PNG `Image` 缓存。不要退回 `img(path)` 让 GPUI 固定 2x 栅格后再逐帧缩放。调用方的
  `dock_raster` 把物理尺寸**只钉在「静止槽位」与「最大放大槽位」两端**（8px 档位在
  `dock_image` 内部再做）：放大动画每帧都变尺寸，若按当前尺寸取档，每帧都会生成新 Image、
  抢图集并使图标闪烁；两端之间都采样这两张。catalog 的图标解析基准同时提到 256px。
- `clarion-shell/src/file_icons.rs`：桌面/Dock/文件夹扇形的**按类型匹配**文件图标。
  `FileKind` 由扩展名（回退 `mime_guess`）判定，图标名走 freedesktop 主题
  （`folder`、`text-x-generic`、`application-pdf`…，MIME 名在主题的 `mimes/` 分类，
  `icons.rs::probe_theme` 必须包含它）；主题的 MIME 图标多为全彩 SVG，而 GPUI 的
  `svg()` 只认单色，所以 `icons` 用公开的 `SvgRenderer` 光栅化成 PNG，这里再当图片画。图片/视频/PDF
  优先用 freedesktop 缩略图缓存（`~/.cache/thumbnails/<桶>/<md5(file://uri)>.png`，
  与 Nautilus 共用，校验 `Thumb::MTime`；未命中 30s 后重试），`.svg` 文件直接光栅化
  自身。图片/视频预览走**固定尺寸覆盖**：居中裁成 **4:3**、缩到 256×192、预烘圆角
  （`PREVIEW_ASPECT`/`PREVIEW_RADIUS`），所以无论原始比例都填满同一个卡片框。
  PDF 保留整页比例，居中缩到图标框的 `PAGE_FILL`（0.90），视觉重量与主题类型图标一致，
  不会因为页面撑满而显得过大。所有素材都以 PNG 字节进缓存，按 `(键, 角度)` 旋转（扇形卡片与 Dock 层叠的
  倾斜都走这条路径）。Dock 文件夹扇形通过 `surface_*` 入口使用 `surface:` 前缀，
  `Panel::DockFolder` 真正释放时清掉这部分缓存并交还 GPUI 解码资源；`warm_previews`
  只热缓存 Dock 层叠图标的最多 4 张，扫描阶段不碰表面缓存；面板真正打开后
  `warm_surface_previews` 才异步预热可见批次（第 4–12 张），其余按需加载，
  不把整个文件夹的图片放进缓存。Finder 风格 tag 读 `user.xdg.tags`（逗号分隔），在图标左下画
  最多 3 个色点；`tag_color` 对常见颜色名做中英映射，其余按名字哈希取色。新增图标
  类型只需要补 `kind`/`icon_name` 两处。
- 全屏启动台（`Panel::Apps`，`view/macos_launchpad.rs`）：**行少列多、左右翻页**。
  页面形状由 `launchpad_metrics(可用宽, 可用高)` 决定（5–9 列 × 2–5 行，页高固定），
  每页 `columns × rows`，页数由选择派生（`launchpad_page`，`selection / per_page` 并夹取），
  所以键盘 `↑/↓` 跨页自然翻页；左右边缘是圆形 `launchpad-prev/next` 箭头（不足一页
  不显示，首/末页淡出），底部 `launchpad-page-<i>` 圆点可点击跳页。搜索栏是
  `TextInput::with_capsule`（紧凑字号、无自带边框）外套 44px 高胶囊，前缀放大镜
  （主题 `system-search-symbolic`，回退 `search.svg`）。
- `clarion-shell/src/view/spotlight.rs`：启动台弹窗（`Panel::Spotlight`）的搜索栏与评分
  结果列表；几何在 `panels.rs`（`SPOTLIGHT_WIDTH` 740 × 0.85 高 modal，左右内边距 18、上下 10）。页眉仿 macOS
  Applications 面板：无框大号搜索行（`TextInput::with_bare`，按主题上色，应用图标走
  `software-store-symbolic`）+ 圆形关闭钮 + 分隔线（2px，两侧各多 3px 间距）。
  应用体下方是**类别 tag 栏**（catalog 里实际存在的每个 `AppCategory` 一个 tag，
  点击过滤、再点取消，`palette_category` 状态；`palette_visible_apps` 是过滤后的
  应用列表——网格与列表都必须用它，直接用 `palette_apps` 会让过滤失效），命令体
  保持单枚模式 chip。网格 5 列、位点 132×110（tile 内上下内边距 ~7、图标-标签间距 8）、图标 72：每行渲染 5 个等宽
  slot（`flex_1`，tile 在 slot 内居中，不足 5 个用空 slot 占位），整行铺满弹窗内宽、
  左右对称，纵向间距 10；节头右侧「N 项」12px、「更多」13px，节间分隔块 10px；
  页眉右上角是无背景的 `wine-symbolic` 图标（28px，比左侧图标小一号，预留
  「返回主搜索」）。基准字号 14、搜索行 22，文本一律 nowrap + 省略号折叠。
  静置网格每个分类**只显示一行**（靠左），超过一行的分类在节头加「更多」按钮——
  点击后 tag 栏仅选中该分类并铺开其全部应用（不横向滚动）；键盘提示行已移除；
  键盘选择/滚动按分区平面序（`palette_app_at`/`palette_selection_into_view`），
  有查询词或选中 tag 时退回单一扁平块。
  弹窗圆角 26（`SPOTLIGHT_RADIUS`，
  合成器磨砂区域半径必须与之一致，否则 blur 会以方角探出圆角）、外框 2px 但近乎透明
  （`fg` 9%，让磨砂壁纸透出颜色）；出现时背景 dim（`p.scrim`，随 ride 淡入）+ 边框
  向内的柔性渐变（`popup_rim_wash`，四条 linear_gradient 拼 inner shadow）；
  **不加外侧投影**——本 gpui 的 box shadow 不随圆角裁剪，大圆角下会露出方角。
  UI svg 图标先查系统图标主题的 symbolic 变体
  （`icons::symbolic` 映射 → `icons::resolve`），缺失时回退 `assets/icons/` 随包文件。
  剪贴板页默认使用详情布局；顶部快捷栏的内容标签右侧是布局开关与暂停开关，
  `Alt+D` 切换紧凑/详情，`Alt+S` 切换暂停记录（暂停时图标与文字使用强调色），
  `清空未置顶` 暂不暴露。外部打开剪贴板页唯一使用 `clarion-shell-msg clipboard`，
  不再保留 `recent`、`recent-content` 或命令目录中的 `shell.recent`。
- `crates/clarion-launcher/`：无 GPUI/Wayland 依赖的纯逻辑层——`search.rs`（评分阶梯）、
  `session.rs`（模式/工具/覆盖/斜杠路由）、`commands.rs`（39 条斜杠/
  动作命令，其中 19 条 `CommandKind::Action`）、`usage.rs`（启动历史）。新逻辑能在这里
  单测就不要写进 shell。`AppOrder` 在 `clarion-preferences`；catalog 在
  `crates/clarion-app-catalog`，launch 是 `crates/clarion-launcher/src/launch` 模块。
- 动作目录（P2 第一批）：`commands.rs` 里新增系统动作（`system.lock`/`logout`/
  `suspend`/`reboot`/`shutdown`）、shell 面板（截图/通知中心/剪贴板（Spotlight）/控制中心）与设置
  开关（启动台呈现、壁纸、减少动效、Dock 自动隐藏）。可执行白名单在
  `view/spotlight.rs::action_ready`，动作映射在 `palette_apply`；系统动作走
  `Action::System(SystemAction)` → worker 的 `backend::Command::System`（`loginctl
  lock-session`/`terminate-session`，`systemctl suspend|reboot|poweroff`，超时 10s），
  弹窗随即关闭。测试用 `testing::capture_backend` 换掉真实 worker，绝不会真的关机。

## 资源与诊断约束

- `clarion-shell/src/allocator.rs`：glibc `M_ARENA_MAX=2`、固定
  `M_MMAP_THRESHOLD=512 KiB`（避免大块释放后动态阈值把缓冲留在 arena）；Host 最后
  一次状态变化 30 秒后做一次性 `malloc_trim(0)` 然后重新 park
  （`scheduler::IDLE_TRIM_DELAY`）。Settings 启动也做同样的 glibc 配置。
- Shell/Settings 启动后通过 `clarion-residency` 在 8s、60s、之后每 10 分钟释放一次
  只读文件映射程序代码；只处理 loader 列出的对象（自身及 ≥16 MiB 的库），且整段在
  pagemap 中都必须仍是文件的干净页。不要恢复扫描 `/proc/self/maps` 或对字体/堆做
  `MADV_DONTNEED`。
- `window_options` 对真实 layer surface 设 `inactive_frame_interval: None`（layer
  surface 不会 active，否则被压到 ~30fps）；preview 窗口保留默认节流。
- 输出几何以合成器 `LogicalOutput` 为准，GPUI display bounds 只作兜底；`App::observe_displays`
  在平台报告 display bounds/刷新变化时立即重跑 `reconcile_outputs`，不等 3 秒后端轮询。
- `clarion-shell/tests/startup_budget.rs` 是 headless `--check --preview` 启动预算：不创建/
  扫描 XDG 目录、2 秒内退出；面板 manifest 注册是纯元数据，普通固定文件夹不在启动时扫描。
- `clarion-shell-msg {frames,views,memory}` JSON 诊断；`scripts/resource-check.py`
  是只读空闲预算检查（CPU/PSS/RSS/线程/子进程；`nvidia-smi` 可用时加进程级
  GPU 显存 ≤512 MiB）；`frames` 在可连接合成器时附带 `compositor_frame_timings`。
  `scripts/check_shell_durations.py`
  对生产代码的 `Duration::from_millis` 字面量做 ratchet（基线在
  `scripts/shell_durations_baseline.json`）。
- `third_party/gpui/0001-glass-region.patch` 的 Wayland 后端会归一化并缓存
  input/glass region，相同 region 不再创建 `wl_region`/commit；glass 变化直接
  commit，不 `request_redraw`。改该补丁后跑 `scripts/test_vendor_records.py` 与
  `scripts/prepare-gpui.py --force`。

## Shell 设计约束

- 透明度统一走 `SurfaceAppearance`；**文字 alpha 恒为 1.0**，只对背景做透明。
- 弹窗红色关闭钮统一用 `view::POPUP_CLOSE_SIZE`（16px）；应用选择器的搜索框用完全圆角胶囊。
- 控制中心与 Spotlight 共用半透明 2px 边线（`p.fg.opacity(0.09)`）；顶部的设置胶囊
  用更实的 `p.fg.opacity(0.30)` 边线，图标 17、文字 13，中间留 `scaled(13)`（约一个字）。
- 应用选择器、显示简介、关于本机共用 `SPOTLIGHT_RADIUS`（31px）的外圆角；简介卡片
  560px 宽、200px 文件图标和 22px 文件名，关于本机 420px 宽，正文/规格统一 14px。
- 磨砂只覆盖「名称标签板」本身（不含图标、层叠图标、reveal 圆钮），形状等于标签板
  自身的旋转圆角矩形。磨砂是合成器的二值区域，不能随透明度淡出，因此淡出前必须先
  撤销区域（扇形收回时 `fan_opacity > 0.15` 才上报）。
- 顶栏是 `LayerShellKeyboardInteractivity::None`：点它不会改变键盘焦点。所以
  `Host::open()` 优先使用 `Action::on_output()` 带来的「发起点击的表面输出」
  （`Host::dispatch_output`），否则回退 `active_output()`。任何 bar/Dock 上的
  新弹窗入口都必须包 `Action::on_output`，否则会在焦点所在的显示器上弹出。
- `Panel::DockFolder` 的扇形是独立全屏面板：Dock tile 在扇形打开时显示折叠控件，
  关闭时通过 `DockViewMotion::folder_fan_root` 检测过渡并复用 `folder_appear`
  播放图标生长，避免图标单帧跳出。
- 面板窗口的 output 决定其尺寸/位置/display；`ShellView.output` 与 `Host.outputs`
  的键同名。
- 启动台有两种呈现（`Preferences.launcher_presentation`：`fullscreen` 默认 / `palette`）。
  **所有启动台入口统一用 `Action::Launcher`**（按偏好选 `Panel::Apps` 或
  `Panel::Spotlight`），`clarion-shell-msg spotlight` 才强制弹窗；Dock tile 入口仍要包
  `Action::on_output`。不要再直接写 `Action::Panel(Panel::Apps)` 当启动台入口。

## 窗口排布策略

窗口的几何、焦点和 MRU 由 workspace 持有；排布方式由 `src/layout/presentation.rs`
的 `Arrangement` 策略表达，`WindowPolicy` 同时携带当前的 `TilingMode`。台前调度是叠加在
普通 tiling 上的 workspace rail，不收集、不隐藏任何窗口，所以 `Layout::active_arrangement()`
始终返回 `Tiling`，`window_policy(output)` 也按当前 workspace 的 tiling 模式工作。

Stage Manager 的左侧浮动 rail 是 workspace 列表，不是窗口组列表。
`Layout::stage_manager_workspaces(output)` 返回每个 workspace 的 id、名称、完整 live window
列表、focused window 和该 workspace 的 view size；成员按 workspace 的稳定布局顺序（从左到右）排列，
不能把 active window 提前，也不能按 app id 重排图标；rail 用 workspace view size 决定卡片宽高比。
`StageRailCard::members` 仍是 workspace 内所有窗口，但只有 `front`（该 workspace 的 focused
window）会以 live toplevel 纹理进入卡片；其余成员只画最多两层圆角 plate 和图标行，不再采样窗口内容，
所以采样成本与窗口数无关。`stage_fade` 小于 1 的窗口必须跳过 background effect（blur/xray），
否则窗口内容淡出后背景模糊会留下尾帧；完整的窗口仍然照常渲染背景效果。`front` 画在栈顶（左上），plate 向右下偏移并先绘制（z 在
`front` 下面），不能把 focused 卡放在栈底。四边形的提交顺序是窗口 quad → 不透明 front plate → 后面的 rear plates；反过来写会让底板盖住
窗口，整张卡变黑。front 底板必须**不透明**，否则后面 plate 会从窗口内容的 letterbox 透明边
透出来，看起来像盖了一层半透明黑卡。多窗口 stack 的卡片尺寸用 **front 窗口的 fit rect**
（不是 slot 的 0.92 倍），窗口内容正好铺满卡片，后面的 plate 也用同一尺寸；否则 top 卡会像
“把窗口纹理贴在一张大卡片上”，和后面的纯色卡观感不一致。卡片 `front` 由 `StageWorkspaceCard::focused` 提供，
必须保证它属于 `members`，否则回退到第一个成员。part-texture cache 由 `StageManagerUi` 持有，按 part 参数寻址；每帧结束时淘汰旧 generation。点击卡片调用 `Layout::switch_workspace_on_output`，
只切换 workspace，保留该 workspace 原有的 scrolling/Dwindle/floating、窗口位置和焦点。
把正在拖动的窗口放到 workspace 卡片上调用
`Layout::move_interactive_window_to_workspace`：先取消原拖动，再把该窗口移到目标
workspace，其他窗口不动。取消会在原位置提交一次插入，随后 `move_to_workspace` 又做
between-workspace 位移；必须在移动后 `stop_move_animations()`，否则两段位移叠加成
窗口越过活动输出、向右上角飞出的单帧。

每张卡左下角的屏幕空间图标行由 `render_app_icons` 绘制，主题缓存 `AppIconCache` 每秒检查
GTK/KDE 当前图标主题，系统主题切换后无需重启合成器或 Shell 就会重建图标。图标行必须
跟随卡片 mesh 的底边：横向按 `cos(angle)` 压缩、纵向按 `tan(angle) * shear` 抬升，
图标本身也横向压缩；否则卡片有透视而图标是一条水平直线，会显得浮在卡外。图标按 app_id
稳定排序，不能按当前焦点窗口顺序绘制，否则切换 workspace 后图标会重排；接收卡在飞行期间
隐藏时仍以 0 alpha 保留在 `icon_cards` 里，用于预热图标缓存，落地首帧就能显示。
workspace 卡片为空时绘制一个可点击的纯色占位，不把空 workspace 从 rail 中隐藏；
移出唯一窗口后只要该 workspace 仍被保留（例如命名 workspace），rail 显示空 + 卡是预期行为。
新出现或重新出现的卡片由 `card_entries` 做约 280ms 的顶部淡入/下滑入场，拖拽把窗口移入或移出 workspace 时也适用。
台前调度 rail 的**唤出/保持区域限制在工作区（working area）内**：指针在顶栏或 Dock
保留带里不会唤出，也不会让已展开的 rail 保持展开（`rail_should_reveal` 同时检查 x 与 y，
x 以 `working_area.loc.x` 为基准）。rail 卡片本身只存在于工作区中部，不会占满屏幕高度。
输入归属同样按卡片而不是整条左侧带：`StageManagerUi::covers` 只对可见卡片矩形返回 true，
卡片上方/下方和卡片间隙的点击会正常落到下方窗口或桌面（`contents_under` 的
`rail_covers` 也用它），滚轮也只在卡片上归 rail。
槽位高度必须把 shear 投影额外高度计入（`rail::projected_extra`），否则
宽 workspace 的卡片会重叠成一条；普通卡片按屏幕 y 排序绘制，滚动/展开动画期间冻结周期纹理刷新。
卡片窗口内容来自 live toplevel 纹理；plate/占位/拖放 part 按静止尺寸缓存，hover/flight 只缩放
四边形，圆角是 `tuning.radius`（16px）的 mesh 遮罩；遮罩用 `MeshVertex::local`（quad-local 0..1）
而不是投影包围盒归一化的 `position`，否则旋转/倾斜的卡片上圆角会错位变小。每个窗口四边形先画一层同圆角、plate 色的
暗色 backing，再画窗口：客户端自带的圆角透明区在缩略图缩小时会消失，backing 让可见圆角始终等于
卡片半径，flight 全程不缩。`StageRailCard::slot_size` 是光栅参考尺寸：workspace 卡用静止槽位，
flight/return 用当前 pose，ghost plate 用 `layout.card`；四边形按 `geometry/slot_size` 缩放。
交接依靠终端吸附和同一张 live 纹理，无需纹理切换。隐私按 `RenderTarget::ScreenCapture` 语义处理；
rail 打开时每 `texture_interval_ms` 请求一帧重采样（默认 100ms）。
多窗口 collect 在点击时就开始飞行（目标用 `preview_switch_card` 预测切换后的槽位），其他窗口在
飞行下面并行淡出，布局切换仍在 `window_fade_ms` 结束时发生；刚变为非活动的工作区卡片在
landing tail（`landing_ms`）内从右侧 40px 滑入，与 incoming 窗口落地同步。

## 依赖注意事项

- `Cargo.lock` 的 `libc` 不再钉在 `0.2.189`：2026-12-22 的 GPUI 同步后，
  `gpui_http_client` 已移除 `zed-async-tar`/`xattr`（旧钉版的原因），而新的
  `parking_lot_core 0.10` 要求 `libc ^0.2.191`，锁现在跟随 `0.2.191`。
  如果将来重新引入 `xattr 0.2.x`，需要再次评估 `libc >= 0.2.190` 移除 `ENOATTR`
  导致的编译失败。
- vendored Smithay 的 winit 后端已按上游适配 `winit 0.31.0-beta.5`（Smithay
  `907cdaa7` 起把 winit 钉在 `=0.31.0-beta.5`；`EventLoop` 不再实现 `AsFd`，Clarion 的
  `native_window.rs` 与上游一样用 `EventLoopAsFd` 包装并走 `pump_events_ext()`）。
  同类依赖升级失败时，先查上游 Smithay 对应改动并照搬，保持 fork diff 最小。

## 客户端全局热键（xx-hotkey-v1）

合成器实现了 wayland-protocols 实验提案 `xx-hotkey-v1`（`src/protocols/xx_hotkey.rs`，
XML 在 `resources/xx-hotkey-v1.xml`）：客户端可注册自己的全局热键，合成器接受/拒绝/撤销，
按下与松开都带 serial（可用于 xdg-activation），并且：

- global 只对**非 restricted** 客户端暴露（没有 consent 流程，沙箱应用走 GlobalShortcuts portal）；
- 用户 KDL `binds` 与 GlobalShortcuts portal 优先于客户端热键：`has_bind_shadowing_xx_hotkey`
  按 trigger + 修饰键（`Mod` 归一化）判定，配置热重载会撤销被新配置遮蔽的热键；
- 鼠标键必须带 Ctrl/Alt/Super，文本键没有修饰键会被拒绝，Compose/dead key 按 dead key 处理。

Shell 通过 `clarion-shell/src/hotkeys.rs` 自己注册 Spotlight 的 **Super+Space**（客户端协议代码
由同一份 XML 生成），收到 `triggered` 后走 `Action::Launcher`；因此不要再在 KDL 里为
`Mod+Space` 写 `spawn clarion-shell-msg launcher`，否则合成器绑定会遮蔽 Shell 的注册。

## 参考实现与后续任务

Clavis（`~/.config/quickshell/clavis`，Quickshell/QML）是 Shell 视觉与交互的参考
实现，**只读，不修改**。Dock 文件夹扇形、操作卡片等都对齐它的做法。

把 Clavis 的 Spotlight 1:1 移植进 Clarion（交互/信息架构对齐，观感按 Clarion）。
评估与分期见 `docs/spotlight-port-evaluation.md`。相关参考：

- `Modules/Launcher/LauncherWindow.qml`、`SpotlightSearchBar.qml`、`SpotlightResultsPanel.qml`、
  `SpotlightSearchProvider.qml`、`SpotlightCommandProvider.qml`、`SpotlightFileProvider.qml`、
  `SpotlightClipboardProvider.qml`、`SpotlightAppProvider.qml`、`SpotlightWallpaperProvider.qml`、
  `SpotlightToolPanel.qml`、`SpotlightModeMorphSurface.qml`、`SpotlightStyle.qml`
- `Common/functions/SpotlightCommands.js`、`SpotlightLocalSearch.js`、
  `Common/generated/SearchCatalog.js`
- `Services/` 下的 FileSearch/Clipboard/Application 等 provider 服务

进度：P1a 已完成（纯逻辑四模块、`launcher_presentation` 设置项、`Panel::Spotlight`
弹窗 + 评分列表 + 键盘导航、Dock/IPC 分流）。后续 P1b（模式轨、命令列表、分组结果）、
P1c（剪贴板模式）、P2（持久化/目录/排序）、P3（文件 walker、工具）。

## 当前分支状态（2026-10-25）

下面这段是 2026-10-25 的快照，只作历史参考（分支与未提交状态都过了时，测试基线以「约定」里的 475 为准）。

- 分支 `dock/folder-pin`，比 `origin/dock/folder-pin` 领先 7 个提交（含合并 main、
  `libc` 钉版、winit beta.3 适配），尚未 push。
- 最近完成：Dock 文件夹扇形精修（实底标签板、切线层叠、clavis 式尾部操作卡片）、
  收起磨砂闪帧、图标生长入场、托盘/bar 弹窗按点击显示器归属。
- Spotlight P1a/P1b（未提交）：`clarion-launcher` 新增 `search/session/commands/usage`
  （60 tests，新增 `serde`/`serde_json` 依赖）；shell 新增 `launcher_presentation`、
  `spotlight_app_layout`、`spotlight_app_order` 偏好与设置分段控件、`Panel::Spotlight`、
  `Action::Launcher`、`view/spotlight.rs`（应用网格/列表、命令列表、斜杠补全、覆盖项、
  `Backspace`/`esc` 回退、右键菜单——菜单是独立的 `Surface::LauncherMenu` 全屏磨砂
  surface（启动台窗口保留在下面，`Host.menu` 单独持有；只有独立窗口才能让合成器模糊
  卡片背后的启动台内容，也彻底隔离 hover/点击），`esc`/点外部先关菜单再关启动台）；
  启动历史由 worker 落盘；测试基线 223 passed / 1 ignored。

## 系统设置（GPUI，`clarion-settings`）

- 唯一设置应用；共享逻辑在 `clarion-settings-core`（无损 KDL 编辑、校验、原子写入、
  重载请求、`CommonSettings`），Shell 偏好模型在 `clarion-preferences`（Shell 与设置
  应用共享，避免互相依赖）。
- 视觉 token 在 `clarion-settings/src/theme.rs`；尺寸表：窗口 1200×900、
  侧栏 340、顶栏 70、导航胶囊 46/按钮 38、行高 50、窗口圆角 26、面板/卡片 16。
- 分层：窗口半透明主题底色（约 2/3 不透明）→ 侧栏/详情 10% chrome 洗色 →
  卡片；顶栏不画填充，滚动视口从顶栏下方开始，保证顶部没有色差。
- 边框随主题反转：暗色用浅色发丝线，浅色用深蓝发丝线。
- 组件复用：只用 `widgets::section/row/stack/toggle/slider_row/text_row/color_swatch/button/label`；多选项
  一律 `dropdown_control`（值 + 圆形 chip，仅圆形可点；菜单是独立全屏
  layer-shell overlay，卡片轮廓作为 glass region，距按钮 4px）。不要新增
  内联分段控件或一次性按钮。
- 两条写入路径：Shell 偏好用 `change`/`toggle_row` → `preferences-patch`；
  合成器配置用 `common_change`/`common_toggle_row` → 350ms 防抖后台
  `apply_common_settings`（一次只写一份）。设置项审计测试要求 `Preferences`
  序列化字段与 `PATCH_KEYS` 一致，`CommonSettings` 每个字段都在 `apply()` 的
  `changed!/scalar!/pair!` 中出现；新增字段先补审计。
- 设置项审计：`Preferences` 序列化字段与 `PATCH_KEYS` 一致；`CommonSettings` 每个
  字段都在 `apply()` 的 `changed!/scalar!/pair!` 中出现；`clarion-shell/tests/settings_audit.rs`
  要求每个 `Preferences` 字段要么被 Shell 生产代码引用、要么在
  `clarion_preferences::LOCKED_PREFERENCE_FIELDS` 中并在设置页用
  `widgets::locked_row(title, id, reason, ...)` 显示禁用开关与原因（当前
  `bar_auto_hide`、`show_downloads`）。新增设置先补消费或 locked 行与审计。
- 新增页面：在 `nav.rs` 登记（有真实页面才设 `implemented: true`），在
  `SettingsApp::page` 分发；配置逻辑优先放进 `clarion-settings-core` 并补测试。
- 静态资源统一在 `clarion-settings/assets/`：`clarion-settings.png` 供桌面入口与
  各打包脚本安装，`icons/` 由 `src/icons.rs` / `main.rs` 用 `include_bytes!` 嵌入；
  不要在 `src/` 下新增资源目录。
- 外观页含壁纸模块：`preferences.wallpaper_dir` 决定壁纸库与 Spotlight 图片模式的唯一
  搜索目录（空值回退传统图片目录），最近使用的壁纸来自 Shell `wallpaper.json` 的
  `history`，缩略图在后台解码；主题预览把当前壁纸铺进浅色/深色卡片，示例窗口的侧栏
  与底部胶囊使用主题强调色；强调色列表末尾的自定义色按钮复用颜色选择器，只提交
  不透明的 `#rrggbb`。主题区还列出 GTK 系统主题、图标主题与鼠标主题（按 Dark/Light
  家族分组，Light 缺省时用基础名；切换浅色/深色会同步变体）：主题/图标写入
  `~/.config/gtk-{3,4}.0/settings.ini`，图标切换后通过 Shell 的 `reload-icons` 命令
  立即重载；鼠标主题同时写入 Clarion 配置。下拉菜单最多 200px 宽、按内容收缩、长列表
  可滚动，左侧固定勾选列。设置应用通过 `set-wallpaper <json>` 命令让 Shell 应用历史壁纸；
  目录选择走 GPUI 的 `prompt_for_paths`。
- 打开编辑配置文件的应用弹窗与桌面 Open With/Info 弹窗共用内边距（约 14px）和标题栏
  风格：左侧红色关闭钮 + 右对齐的“打开方式”胶囊（略深、低透明度背景）同一行，
  文件名/路径居中；应用列表可滚动选择。
- 已迁移：关于本机（原概览）、外观、程序坞、菜单栏、辅助功能、窗口与动效、窗口布局、
  键盘、输入设备（触控板/鼠标/指点杆的高级项）、调度中心、显示器（分辨率/刷新率/缩放/
  方向/HDR/VRR/色深，走 15 秒输出预览确认）、电源与锁屏（idle 空闲/熄屏/锁定）、
  系统（截图路径、Xwayland、客户端装饰、剪贴板主选区、热键提示与配置通知）。
  窗口细节位于页面顶部：边框/光环预览固定在页头，下方列表滚动时预览仍按当前参数
  实时重绘；提示文本统一为 `help-hint-symbolic` 形状的上角标，hover 才显示 tooltip。
  边框含边框/光环/阴影颜色与阴影参数、标签指示器、插入提示、活动渐变（起止色合并为
  一行色块 + 渐变条，角度/旋转合并为两个圆环拨盘；关闭渐变会写回纯色，渐变记忆保存
  在边框旁的注释中）；布局页含 struts、非活动窗口淡化、工作区/全屏背景色、
  圆角柔和度、可视化预设列宽/窗高（比例/固定像素，可点选编辑、增删）；调度中心含
  概览风格/缩放/背景色、工作区阴影与窗口增强（弹性窗口/窗口立体展开），
  不再列出实时工作区/窗口清单；窗口与动效页含“工作区切换动画”下拉
  （关闭 / 工作区滑动 / Cube 翻转），映射到已有的 workspace-switch 与 cube 配置。
  “工作区滑动”在台前调度开启时走 workspace 飞行动画，而且**一次只做一侧**（`StageSwapMode`）：
  目标 workspace 非空时只飞 incoming focused window（`Incoming`）。它的飞行在**点击时立即开始**
  （`begin_incoming_stage_swap`），当前 workspace 的窗口同时用 `window_fade_ms`（默认 160ms，
  `Layout::set_stage_fades`，不建纹理）淡出；淡出结束后才切换布局
  （`finish_incoming_stage_switch`），飞行继续。目标 workspace 为空时只飞 outgoing focused
  window（`Outgoing`），当前 workspace 的非 focused 窗口先淡出。这样每次切换只产生一张飞行纹理，
  与窗口数无关，而且飞入不会等待旧窗口淡出。目标 workspace 的
  其他窗口在 focused 窗口落地后淡入。接收卡在飞行的大部分时间保持 alpha 0，并且飞行
  **端点用卡片的内容矩形**而不是卡片外框（`card_content_rect`，与卡片纹理里窗口的
  letterbox fit 相同），所以收纳的最后是窗口内容落在卡片内容的位置、恢复也从同一位置起飞。
  末尾按**姿态**交接：`linear_progress >= WORKSPACE_LANDING_HANDOFF`（0.985，最后约 1–2 帧）
  或姿态距目标 ≤1px 时，同一帧隐藏飞行卡、接收卡置 alpha 1，不做淡入、不做横向滑入——飞行的
  窗口就是卡片内容，卡片不会先于窗口出现。图标行**挂在飞行窗口上**：收纳时图标行用
  `outgoing_pose` 跟随窗口移动，并在飞行前 30%（`WORKSPACE_ICON_APPEAR_SHARE`）内淡入，
  飞行终点是卡片**投影后**的内容矩形（`projected_content_rect`：卡片 mesh 以槽位左缘为铰链，
  内容要按 `m * cos(angle)` / `m.x * sin(angle) * shear` 平移），不是原始 content 偏移；
  这样飞行窗口和它的 plate 在交接帧与静态卡片完全重合，不会在边缘留下分界线。
  交接时已经完整，交接后固定在卡片槽位；它整体内缩（`pad = clamp(卡片宽 * 6%, 4..10)`，
  超宽时压缩 step），不会再贴屏幕左缘。
  多窗口 workspace 收纳时，focused 身后的 plate 作为**运动残影**跟着飞
  （`WORKSPACE_PLATE_KEY`）：它们不单独走路径，而是共享 focused 的姿态
  （缩放/角度/shear），第一帧就正好藏在窗口背后（offset 0，不会凭空出现），随运动按
  `WORKSPACE_PLATE_TRAIL` 的正弦拖尾（`WORKSPACE_PLATE_ALPHA` 起步、交接时到 1），在飞行后段（`WORKSPACE_PLATE_SETTLE`，到 `WORKSPACE_PLATE_SETTLE_END`）
  收进卡片自身的 plate 偏移并回到全不透明，交接帧与接收卡的 plate 四边形完全重合。
  plate textures 是缓存的静态 part texture，同一次飞行共用（`stack_layout` 统一布局）；不要恢复“整卡合成”、
  成员窗口飞行卡或窗口尺寸的离屏纹理，那是之前的卡顿/突兀来源。
  卡片身后的 stack plate 是 **0.5 透明度** 的玻璃板（`stack_plate_pixels` 的
  `opaque=false` 分支；只有紧贴窗口的 front plate 是 1.0），飞行残影与卡片共用同一张
  plate 纹理，所以交接时颜色一致。
  Stage Manager rail 在 plan 阶段按 **`RenderTarget::ScreenCapture`** 预览语义分类隐私
  （由解析后的 front 和 `resolved_card_privacy` 决定）：
  `block-out-from` 的 `fill` 在卡片里是黑块、`hide` 是空槽（只有卡片槽位，不画窗口内容），
  缓存纹理不会把被挡的实时内容带进截图。`RenderSnapshot` 对 `should_hide` 返回无纹理，
  调用方保持槽位但不画内容。
  窗口内容来自 `slot_size` 上的 live toplevel texture：workspace card 通过 stack-aware `card_window_rect`
  letterbox，flight/return 使用完整 pose。parts 在 `slot_size` 光栅化，再按 `geometry/slot_size` 缩放四边形；
  圆角是 `tuning.radius` 的 mesh shader mask。
  过渡可以被“点回来源卡”打断：`stage_manager_workspace_click` 在 `stage_pending_swap` /
  `workspace_swap_output` 期间先用 `swap_workspace_at` 命中卡片（包含尚未 `interactive` 的
  接收卡），命中 `pending.target`、`swap source` 或 `origin` 时取消或反向，其它卡片仍吞掉点击。
  预淡出阶段直接取消 pending/fades；飞行中走 `reverse_workspace_swap`：把当前 pose 作为返回
  起点，`return_pose` 单调插值回窗口或卡片 content（**不做 1.2 倍收集过冲**），`slot_size`
  保持 pose/resting reference，图标行随返回飞行并在最后 20% 淡出；反向开始时布局只切一次，
  落地后 `clear_stage_hidden` 并淡入其余窗口。
  rail 的 reveal/hide、滚动、hover 翻转/放大统一用 `Animation::continuous_ease` 承接
  `velocity()`（`ease_continuous`），中途改向时位置和速度都连续，不再“刹停再加速”。
  接收卡和飞行共享同一个 live quad，终端 snap 让交接精确；`workspace_swap` 期间跳过该卡的
  card-entry 动画，不再做逐卡纹理刷新预算。

  飞行卡在 plan 中排在 workspace 卡之前，确保它始终盖在接收卡上方。飞行卡片的角度从舞台姿态过渡到静止
  rail 卡片的角度（返程反向），落点与随后绘制的卡片一致；
  接收卡不再有独立横向滑入；图标行跟随飞行窗口移动，交接后落回槽位。收纳以窗口自身 40%/50% 的
  pivot（`FLIGHT_PIVOT_X/Y`，中间偏左）为锚点：前 70% 缓慢左移并收缩到卡片尺寸的
  120%（pivot 用 `progress^3`，不是静止），最后 30% 移动加速、尺寸变化变慢（只剩 20%）。
  pivot 走 `flight_pivot_path` 的二次贝塞尔弧线（法向 bow，最多 32px），不是直线；
  不能插值 top-left，否则窗口会往左上角塌陷。恢复是反过程：前 30% 离开卡片、
  尺寸从 100% 增至 120%，后 70% 到达窗口位置后放大到完整窗口。飞行总时长默认 800ms。
  “工作区切换曲线”里有平滑（默认，`ease-out`）、标准（`ease-in-out`）和线性；
  平滑曲线让恢复末段的窗口放大减速，避免字体在最后一帧发虚闪烁（写入
  `animations.workspace-switch.curve`，台前调度飞行复用该曲线）。飞行卡始终使用
  `StageRailTuning.radius` 的固定圆角，不做圆角大小动画；focused 飞行卡纹理必须使用固定的
  最大槽位，不能按每帧几何尺寸逐档重建；大窗口从 rail 恢复时每 8px 重绘会触发
  `Vulkan OffscreenAllocation is pending`，表现为侧面飞回桌面末尾卡顿。纹理分配失败时
  必须复用该卡片上一帧的纹理，不能直接丢弃卡片；否则恢复末尾会缺帧/跳变。
  rail 卡片同时重排：被点击的 workspace 卡片离场成为 ghost，刚变成非活动的接收卡
  在飞行期间保持隐藏（不让卡片先于窗口出现），其他卡片在飞行前 50% 完成平移；后 50%
  只有窗口向静止接收卡收拢，落地后接收卡才显示。outgoing 飞行读取接收卡的最终
  geometry/angle 作为落点，不会停在一个已经移走的旧位置。
  空 active workspace 切到有窗口的 workspace 也走飞行（没有 outgoing 时只播放 incoming）。
  Cube/关闭不变。
- 窗口布局页含触发角：`gestures.hot-corners` 的四个开关，以及每角可选的
  `top-left-action`/`top-right-action`/`bottom-left-action`/`bottom-right-action`
  （overview、expo、window-spread、launcher、control-center、settings、none；
  缺省保持旧行为）。合成器需同步重建后才会识别这些动作节点。
- 颜色字段用 `color_swatch` 圆形控件 + 窗内 HSV/透明度弹窗（可点选、可拖动，不提供手输颜色）；
  新增配置页优先复用 `text_row`（主题、XKB、锁定命令）和现有 slider/dropdown/toggle；
  配置读取是本地小文件同步完成，输出/设备能力等慢数据仍走既有异步加载与骨架。
