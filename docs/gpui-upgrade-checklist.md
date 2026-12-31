# GPUI 升级审查备忘

这份备忘适用于**每一次**修改 `third_party/gpui/BASE` 的 `rev`，包括补丁 rebase、
`flake.nix` 的 tarball/hash 更新，以及之后的 Shell/Settings 构建。升级不是“把
`BASE` 指到新 commit、补丁能 apply 就结束”；每次都要重新回答下面三个问题，并把
结论写回本文件或对应的 PR/提交说明。

## 三个必答问题

### 1. 上游的新实现是否比我们现在的做法更优？

从代码组织、维护成本、实现复杂度和性能四个方面比较，而不是只看 API 是否存在。

要检查的内容：

- 上游是否新增/公开了与 Clarion 自有模块对应的 API（SVG、图片解码、缓存、动画、
  事件、窗口创建、拖放、字体、输入等）。
- 上游实现是否覆盖了我们的边界条件：全彩图标、内嵌 raster、精确物理尺寸、
  多输出/缩放、主题切换、异步/后台任务。
- 上游实现是否减少代码量或状态：能否删掉 Clarion 的包装层、辅助结构或重复缓存。
- 如果上游实现暂时不满足需求，缺的是**通用能力**还是 Clarion 的业务策略？
  通用能力优先补上游（patch/PR），业务策略留在 Clarion。
- 原型验证后再决定迁移，不能只看文档；至少跑 Shell/Settings 测试，并做一次实际
  启动/Dock/Spotlight 冒烟。

当前可直接对照的例子：

- `SvgRenderer` / `App::svg_renderer()` 已成为公开的全彩 SVG 路径，
  Shell/Settings 不再直接依赖 resvg；这是“上游更优”的典型迁移。
- 最新上游（`7a314005`）让 `img()` 的 SVG 按实际绘制尺寸光栅化，并把解析后的
  SVG 保留在 `RenderImage` 上。Dock 的 `dock_image` 桶缓存因此仍有明确理由
  （见 Q3），而 `icons::image` 的 PNG 缓存已删除，trash 改走 `dock_image`。
- GPUI 的 `image` feature 在 `default-features = false` 时会让
  `DefaultImageDecoder` 变成 no-op。这属于“能力开关”而不是实现优劣，但每次
  升级都必须检查，否则顶栏位图、Dock 文件夹、Spotlight 照片会整体空白。
- `ImageFormat::SVG`、`RenderImage.svg`、`SvgRenderer::ParsedSvg` 的保留策略
  可能让“先编码 PNG 再交给 `Image`”的路径变得多余；需要按内存/CPU 实测决定，
  不要默认保留旧路径。

### 2. 是否尽可能用了 GPUI 内建的统一方式？

重点审视 Clarion 为了绕开早期 GPUI 限制而做的“曲线救国”实现：

- **渲染**：优先用 `img` / `svg` / `SvgRenderer` / `RenderImage`，不要重新引入
  第二套 SVG/图片光栅化器。
- **图片解码**：由 GPUI 的 `ImageDecoder` 负责；不要自建 PNG/JPEG 解码缓存，
  除非上游解码路径无法满足尺寸/同步性要求。
- **事件**：优先用 `InteractiveElement` / `Interactivity` 的 listener、GPUI 的
  drag/drop、window 事件，而不是自己转发平台事件。
- **窗口/平台**：优先用公开的 `Window`/`App`/`PlatformWindow` API；需要新能力时
  先确认是否已有公开 API，确有必要再加最小 patch。
- **资源与字体**：优先走 `AssetSource`、`TextSystem`、GPUI 字体解析，避免另建
  字体库或资源解析。
- **动画/帧**：优先用 GPUI 的 animation/atlas/frame 生命周期，避免自己维护
  第二套重绘或缓存时钟。

补丁审查规则：

- 每个 `third_party/gpui/*.patch` 都要在这次升级中重新检查是否已被上游吸收。
  已吸收的补丁必须删除，并把 `BASE` 提升到包含它的 commit。
- 补丁应尽量只改通用能力，不改 Clarion 的业务策略；能用公开 API 组合解决的，
  不要新增 patch。
- 补丁的上下文要尽量小、文件路径要稳定；不要依赖易变的 import 列表或长文档注释。
- 当前补丁的复核清单（每次升级逐项确认）：

  | patch | 上游是否已有 | 备注 |
  | --- | --- | --- |
  | `0001-glass-region.patch` | 否 | Wayland 磨砂区域独立于 input region |
  | `0002-text-rotation.patch` | 否 | 字形旋转，布局/hitbox 保持轴对齐；同时覆盖 `SubpixelSprite` |
  | `0003-open-window-sync.patch` | 否（仍为 `pub(crate)`） | 同步创建窗口 |
  | `0004-window-handle-dispatch.patch` | 否 | WindowHandle 转发合成输入 |
  | `0005-external-drag.patch` | 否（`PlatformWindow` hook 已公开，`Window` 包装仍缺） | 暴露原生文件拖拽启动 |
  | `0006-external-paths-new.patch` | 否 | `ExternalPaths::new` |
  | `0007-file-drop-ended.patch` | 否（监听器已统一到 `mouse_listeners`） | `on_file_drop_ended` |
  | `0008-cap-dispatcher-workers.patch` | 否 | 后台 worker 上限 8 |

  这张表是**本次升级时**的状态，不是永久结论；下次升级必须重新核对。

### 3. 我们之前的缓存，在新实现下还有必要吗？

Clarion 有多层缓存，升级后要逐项判断是“仍然避免重复工作”还是“只是和上游缓存
重复、白占内存”：

- `clarion-shell/src/icons.rs`
  - `artwork` / `cached`：主题 SVG 光栅化后的 PNG 字节。
  - `image`：PNG 字节 + `Image`。
  - `dock_image`：按 8px 物理尺寸桶缓存的 `RenderImage`。
- `clarion-shell/src/file_icons.rs`
  - 文件预览/类型图标的 PNG 字节、旋转结果、surface 作用域缓存。
- `clarion-shell/src/view.rs`
  - `image_cache`：history/wallpaper/tray/media/menu 的 `Image`。
- 其他：catalog、缩略图、壁纸/主题查找缓存。

逐项问：

- 这次缓存避免的是什么工作：文件 IO、SVG 解析、光栅化、PNG 编解码、GPU 上传、
  还是每帧重新布局？
- 上游现在是否已经缓存了同一层（解码后的 `RenderImage`、解析后的 `ParsedSvg`、
  paint-size raster、atlas tile）？如果重复，内存是否翻倍？
- 缓存 key 是否仍然覆盖所有影响结果的输入：主题/变体、字体、缩放、输出、
  目标物理尺寸、mtime？升级后有没有新增输入维度？
- 去掉缓存后最坏情况是什么：冷启动多几毫秒、Dock 放大掉帧、文件夹扇形首帧
  卡顿，还是只是重复一次廉价计算？用 profile 和实际交互判断，不要凭感觉。
- 如果保留，记录保留理由和预算（字节数/条目数）；如果删除，确认不会把
  per-frame 工作重新带回 UI 线程。

当前需要重点复测的缓存：

- `dock_image`：上游 `img()` 现在能按绘制尺寸光栅化，`RenderImage` 还会保留
  `ParsedSvg`；我们的 8px 桶缓存是否仍然比上游 atlas 更稳？如果保留，是否还
  需要 PNG 编解码，还是可以直接缓存 `RenderImage`（目前 SVG 路径已经这样）？
- `icons::image`：存 PNG 字节让 GPUI 再异步解码，可能同时保留编码和解码两份；
  对静态尺寸的图标是否可以直接缓存 `RenderImage`/`ImageFormat::SVG`？
- `file_icons` 的旋转/预览 PNG：上游 transformation 能否覆盖？不能覆盖的部分
  （例如固定 4:3 裁切、圆角、旋转缓存）保留，但要去掉重复编码。
- `view::image_cache`：确认它只缓存快照内容，不与 GPUI 的 asset store 重复持有
  同一份像素；淘汰路径必须继续调用 `remove_asset`。

## 每次升级的执行顺序

1. 记录旧/新 `rev`、上游提交摘要和 tarball sha256。
2. 更新 `third_party/gpui/BASE`、`flake.nix`、`docs/gpui-*.md`、`AGENTS.md`。
3. `python3 scripts/prepare-gpui.py --force`，逐个修 patch；能删的补丁先删。
4. 在 `Cargo.toml` 重新核对 GPUI feature（尤其 `image`、`wayland`、
   `test-support`）以及 `resvg`/`image` 等直接依赖是否还需要。
5. 对照本文件三个问题审查代码，记录“迁移/保留/待评估”的结论。
6. `cargo check --locked --offline --workspace`、全量测试、vendor records。
7. release 构建、安装，实际检查：顶栏、Dock 放大/文件夹、Spotlight 壁纸/照片、
   设置页图标、主题切换、内存峰值。
8. 把结论和测量数据补回本文件；未完成的改进留成带上下文的 TODO，不要只写
   “以后优化”。

## 当前工作树的审查状态（2026-12-29）

这里记录**当前未提交改动**对本文件三个问题的回答状态，避免把“检查清单”误当成
“已经完成审查”。结论按改动组分开：

| 改动组 | Q1 上游是否更优 | Q2 是否用 GPUI 统一路径 | Q3 缓存是否仍必要 | 状态 |
| --- | --- | --- | --- | --- |
| GPUI 同步到 `941d56ef` | 是：hover 布局/绘制统一、缓存视图副本隔离、Wayland 剪贴板与长定时器修复直接惠及 Shell | 是：Shell/Settings 继续走 `img`/`SvgRenderer`/公开 hover API；仅迁移 3 处测试 `advance_clock` | 无变化：`dock_image`、`icons::artwork`、`file_icons`、`view::image_cache` 继续保留（见下文） | 三问已复查，8 个补丁仍全部需要 |
| GPUI 同步到 `20a819b7` | 部分：SVG atlas 几何限制和公开的 `ParsedSvg::intrinsic_size` 改善图标绘制；尚未迁移到 intrinsic-size 精确尺寸 | 是：Shell/Settings 使用 `App::svg_renderer()`、GPUI `image` 解码 | 上游缓存语义没有变化：`dock_image` 保留、`icons::image` 已删除；`artwork`/`file_icons` 仍待优化 | 三问已复查，剩余为长期优化 |
| SVG 渲染迁移 | 是：不再自己链接 resvg | 是：`SvgRenderer` + `image` feature | 是：Dock SVG 直接 `RenderImage`、trash 走 `dock_image`，不再维护 `Image` 缓存 | 基本完成 |
| `image` feature 修复 | 不适用（这是 feature 开关） | 是：使用 GPUI `DefaultImageDecoder` | 不适用 | 已完成，有回归测试 |
| 台前调度落地时序 | 不适用（合成器无 GPUI） | 不适用（合成器自己的 Animation） | 不适用 | 不在这三个问题的范围内 |
| Dock tooltip 卡片/箭头 | 不适用（Shell 业务 UI，上游无对应组件） | 部分：使用 GPUI popup/frost 原语，但几何是 Clarion 自有 | 无缓存 | 已按现有统一原语实现 |
| 备忘与文档 | 不适用 | 不适用 | 不适用 | 已完成 |

### `941d56ef` 的三问结论（2026-12-30）

**Q1：上游新实现是否更优？**

- `941d56ef` / `9a76d93e` 把 hover 样式改为在 `window/hover.rs` 中按命中测试统一维护，
  移除了 `ElementHoverState` 与额外的鼠标移动监听；滚动、弹层打开、tap 后文字色和背景色
  不再短暂不一致，Shell 的 `.hover()` / `.group_hover()` 直接受益。
- `9255e2d1` 给同一缓存视图的多次挂载分配独立 `ElementId::ViewCopy`；Clarion 当前没有用
  `Entity::cached`，无需改动，若以后缓存子树可避免副本共享状态。
- `00766835` 的调度器迁移对应用侧任务 API 保持兼容；测试侧移除了
  `BackgroundExecutor::{advance_clock,tick,run_until_parked}` / `block_test`，Clarion 仅需把
  3 处 `background_executor().advance_clock(...)` 改为 `TestAppContext::advance_clock(...)`。
- `1c7044e6`、`4062e1a2`、`020d4714`、`8033604e` 等修复长定时器、Wayland 剪贴板发送、
  `on_drop` guard 与 `WindowOptions::icon`，属于上游更优的通用修复，不需要 Clarion 包装。
- 结论：没有必须采用的新高优 API 迁移；补丁上下文随上游重排，8 个补丁仍全部必要。

**Q2：是否用了 GPUI 统一路径？**

- 继续使用 `img()`/`svg()`/`App::svg_renderer()`、GPUI `image` feature、公开 hover API；
  没有新增平台事件转发或第二套缓存/动画时钟。
- 8 个补丁复核：`0001`（glass region）、`0002`（text rotation）、`0003`（open_window_sync
  仍为私有，补丁公开）、`0004`（WindowHandle dispatch）、`0005`（external drag）、
  `0006`（ExternalPaths::new）、`0007`（on_file_drop_ended，`mouse_listeners` 仍在）、
  `0008`（dispatcher worker 上限，适配新 `LinuxDispatcher::new`）都未被上游吸收。
  其中 `0001`/`0002`/`0003`/`0004`/`0005`/`0006`/`0007`/`0008` 已按新基线重生成。

**Q3：旧缓存是否仍必要？**

- 上游本次没有改变 `RenderImage`/`ParsedSvg`/图片解码的缓存语义；`dock_image` 的 8px 桶、
  `icons::artwork`、`file_icons` 的裁切/圆角/旋转缓存和 `view::image_cache` 仍各有独立职责，
  不新增也不删除。上游修复了缓存视图副本的 element id，不会与 Clarion 的缓存重复持有像素。

### `a56be14b` 的三问结论（2026-12-17）

**Q1：上游新实现是否更优？**

- `243d0e1` 公开了 `ParsedSvg::intrinsic_size`。它可以让 Clarion 按 SVG 自身尺寸
  计算“最长边 = N”的精确 raster，解决非正方形图标当前按宽度约束的问题；但现有
  `SvgSize::Size(square)` 对绝大多数方形图标已经足够，暂不迁移，先记录为候选。
- `9648ef8` 调整了 SVG 在 atlas 限制内的显示几何，`aa77ba4` 调整 sprite atlas
  所有权；这些直接改善 `img()`/`svg()` 的绘制清晰度和裁剪行为，Clarion 不需要
  额外代码。
- `373f140` 等 draw trait、平台输入/窗口修复与我们的补丁兼容，补丁集无需变化。
- 结论：**没有必须采用的新高优实现**；近期更新已经通过 GPUI 内部路径改善图标
  清晰度，`intrinsic_size` 留作非正方形图标的后续优化。

**Q2：是否用了 GPUI 统一路径？**

- Shell/Settings 继续使用 `SvgRenderer` 和 `image` feature，没有重新引入直接
  resvg；`img()` 的 SVG paint-size 路径也由 GPUI 统一处理。
- 仍保留的自有路径均属于 Clarion 业务策略：`icons::artwork` / `file_icons` 的
  4:3 裁切、圆角、旋转，`view::image_cache` 的 snapshot 生命周期；合成器没有 GPUI，
  继续使用同版本 resvg。
- 8 个补丁仍全部需要，本次没有新增补丁。

**Q3：旧缓存是否还有必要？**

- 上游没有新增或改变我们依赖的图片/SVG 缓存语义；`dock_image` 的桶缓存仍保留
  （上游按绘制尺寸缓存，Dock 放大时尺寸连续变化）。
- `icons::image` 已在上一轮删除；`icons::artwork` 和 `file_icons` 的 PNG/旋转缓存
  仍用于裁切、圆角、旋转，保留但继续记录“重复 PNG 编码”优化项。
- `view::image_cache` 仍用于 snapshot 的 `Image` 生命周期，保留并继续在淘汰时
  释放 GPUI asset。
- 结论：**没有需要新增或删除的缓存**；长期优化项不变。

### Q3 的确认结果与剩余优化

`dock_image` 和 `icons::image` 已做出明确结论；以下仍保留的优化项不能因为测试
通过就视为已完成：

1. `dock_image` 的 8px 桶缓存：**保留**
   - 上游 `7a314005` 缓存 SVG raster 的 key 是 `(image_id, painted device size)`；
     Dock 放大时绘制尺寸每帧变化，如果直接把 SVG 交给 `img()`，会按每个绘制尺寸
     生成新的 raster/atlas 条目。Clarion 的 `dock_raster` 只钉住静止/最大两端，
     `dock_image` 预生成固定 `RenderImage`（不带 `svg` 保留），正是为了避开这条
     每帧光栅化路径；8px 桶只负责量化，成本很小。
   - 结论：保留，不需要继续做删除 A/B；若未来上游支持按“逻辑尺寸”复用而忽略
     连续放大的细微差异，再重新评估。
2. `icons::image`：**已删除**
   - trash 改为返回主题路径，经 `dock_image` 走同一套物理尺寸缓存；主题缺失时
     回退 bundled PNG。`IMAGE_CACHE`、`take_evicted_images` 和 `view.rs` 的对应
     释放循环已移除。
3. `icons::artwork` 的 PNG 缓存：**保留，仍有优化空间**
   - `file_icons` 需要 PNG 字节做 4:3 裁切、圆角、旋转，暂时不能只靠上游
     `img()`；但非预览、零旋转的类型图标仍会经历 PNG 编码 + GPUI 解码，值得
     后续确认能否直接走路径/`RenderImage`。
4. `file_icons` 的预览/旋转缓存：**保留**
   - 4:3 裁切、圆角、旋转是 Clarion 的呈现策略，上游 transformation 不等于这些；
     保留，但应检查每次预览是否重复编码 PNG。
5. `view::image_cache`：**保留**
   - 保存 snapshot 的 `Image` 是生命周期需要，不是上游缓存重复；继续保留，
     但必须继续在淘汰时调用 `remove_asset`。

### 当前补丁结论

8 个补丁本次都仍需要；其中 `0003`（`open_window_sync`）、`0006`
（`ExternalPaths::new`）、`0007`（`on_file_drop_ended`）、`0008`（worker cap）
在上游仍是私有/缺失。`0001`、`0005` 只做了上下文/import 适配。下次升级要重新
核对上表，不能沿用“仍然需要”的结论。

## 本次升级（0.2 → `20a819b7`）的结论摘要

- 已迁移 Shell/Settings 的 SVG 到 GPUI `SvgRenderer`，删除了自有 resvg 依赖；
  合成器因无 GPUI 仍保留同版本 `resvg 0.51`。
- 必须启用 GPUI `image` feature，否则 raster 解码为 no-op；已加回归测试
  `icons::tests::raster_images_decode_through_gpui`。
- `0001`、`0005` 因上游窗口/import 改动做了最小上下文调整；其余补丁仍需要。
- `a56be14b` 只新增了公开的 `ParsedSvg::intrinsic_size` 和 SVG atlas 几何限制
  调整；没有必须迁移的新实现，补丁集保持不变。三问结论已单独记录（见上）。
- `dock_image` 桶缓存已确认保留（上游按绘制尺寸缓存，Dock 放大每帧变尺寸）；
  `icons::image` 已删除，trash 走 `dock_image`。`icons::artwork` 与 `file_icons`
  预览缓存的重复编码仍待下一次 profile 决定。

## 2026-12-22 同步（`a56be14b` → `6aa42c98`）

- 旧 rev `a56be14b…`；新 rev `6aa42c98805f7eddafad72376316d0c75cbb0975`（上游 main，
  2026-12-22，85 个提交）。tarball sha256 为
  `a0a3ab1719648d89533f41c295127b88174e1804e1829747d4729a7a56f74e3c`；`flake.nix`
  使用同一份 SRI `sha256-oKOrFxlkjYlTP0HClRJ7iBdOGAThgpdH1HKaelb3Tjw=`。
- 8 个补丁全部重新核对并 rebase，`python3 scripts/prepare-gpui.py --force` 可干净
  apply；`BASE`、`flake.nix`、`AGENTS.md`、`docs/gpui-fork.md` 已同步。
- `Cargo.lock`：GPUI 升级到 `parking_lot 0.13` / `parking_lot_core 0.10`（要求
  `libc ^0.2.191`），同时上游移除 Zed 服务栈后 `gpui_http_client` 不再依赖
  `zed-async-tar`/`xattr`，旧的 `libc 0.2.189` 钉版原因消失，锁升到
  `libc 0.2.191`（新增 `lock_api 0.5`、`blocking`、`hashlink` 等）。
- Shell/Settings 的测试适配新 API：`add_window_view` 返回 owned
  `VisualTestContext`，Entity/WindowHandle 的 `read_with`/`update` 需要 `&`/`&mut`，
  `background_executor` 变为方法且 `advance_clock` 走
  `TestBackgroundExecutorExt`；`show_character_palette` 按上游 deprecation 只在
  macOS 调用。

### 三问结论

**Q1：上游实现是否更优？**

- `App` 在启动时构造、通过 context trait 限定访问（#920）：Clarion 的调用点本来就在
  `Context`/`AppContext` 路径上，不需要迁移；只是测试辅助类型不能再当作 `App` 直接
  传参。
- frame records（#648）、`Interactivity` 字段按需分配（#798）、listener 统一
  （#810）都是 GPUI 内部结构；Clarion 通过公开 listener 使用，没有重复实现需要删。
- 角度构造器与 `percentage` 弃用（#846）：Clarion 没有使用 GPUI 的 `percentage`
  旋转（只有同名的本地百分比格式化函数），无需迁移。
- 文本绘制的 `SubpixelSprite` 现在也接受 `transformation`，`0002` 补丁已覆盖；
  没有新的公开 API 可以替代我们的补丁。
- 结论：**没有必须采用的新高优实现**；升级收益是内部修复与更清晰的 context 边界。

**Q2：是否用了 GPUI 统一路径？**

- 继续使用 `App::svg_renderer()`、`image` feature 与 `SvgRenderer`，没有第二套
  SVG/图片解码器；缓存分层不变。
- 8 个补丁仍全部需要，且都是通用能力：glass region、glyph rotation、同步建窗、
  WindowHandle 事件转发、原生文件拖拽启动、`ExternalPaths::new`、
  `on_file_drop_ended`、worker 上限。本次按上游重组更新了 `0002`（SubpixelSprite）、
  `0007`（`mouse_listeners`）、`0001`/`0003`/`0004`/`0005`（上下文/API 位置）。
- `show_character_palette` 只在 macOS 调用，符合上游的 deprecation 说明。

**Q3：旧缓存是否仍必要？**

- 上游仍按绘制尺寸缓存 SVG raster/atlas，`dock_image` 的 8px 桶仍然必要（Dock
  放大时尺寸连续变化）；`icons::artwork`、`file_icons` 的裁切/圆角/旋转、
  `view::image_cache` 的 snapshot 生命周期都没有上游替代。
- 没有新增重复缓存；结论与上次一致（保留，长期优化项不变）。

### 门禁

- `cargo check --locked --offline --workspace`：通过，无新增警告。
- `cargo test --locked --offline --workspace`：**2636 passed / 0 failed / 202 ignored**
  （`clarion` lib 1299/198、`clarion-shell` 534/2、`clarion-settings` 25、
  `clarion-settings-core` 124/1）。
- `cargo build --locked --offline --release -p clarion-shell -p clarion-settings`：通过。
- 未安装/未重启 Shell；实际 UI 冒烟（顶栏、Dock 放大/文件夹、Spotlight 壁纸/照片、
  设置图标、主题切换、内存峰值）需要安装后由人工完成。


## 2026-12-23 同步（`6aa42c98` → `f1443927`）

- 旧 rev `6aa42c98…`；新 rev `f1443927ec74d780d5e11569cc8eaf6ea1d56fbd`（上游 main，
  2026-12-23）。tarball sha256 为
  `e0e6ba032f4748a01e70e28b04ff6b1a253c23653de793a23238f274821d203a`；`flake.nix`
  使用同一份 SRI `sha256-4Oa6Ay9HSKAecOKLBP9rGiU8I2U955OiMjjydIIdIDo=`。
- 8 个补丁重新核对后仍全部适用；`0003` 因上游 `b07581d` 把 `open_window_sync`
  改回私有 `fn`，hunk 上下文从 `pub(crate)` 调整过来。`BASE`、`flake.nix`、
  `AGENTS.md`、`docs/gpui-fork.md` 已同步。
- Shell/Settings 迁移 `ClipboardKind` API；`ScrollWheelEvent::pixel_delta` 增加
  viewport 参数；测试平台把任务排空与显示 tick 拆开，相关测试改用
  `run_until_parked_with_frame`，Dock 动画测试按 16ms 步进模拟 epoch，避免把弹簧
  首帧当成最终姿态。

### 三问结论

**Q1：上游实现是否更优？**

- 本次主要是测试平台重构（`TestPlatform`/`VisualTestAppContext`、frame/tick 拆分）
  和剪贴板、scroll API 整理，没有新的产品渲染实现可替代 Clarion 的图标/SVG 路径。
- `ClipboardKind` 比旧的 `read_from_clipboard`/`write_to_clipboard` 更明确，已采用；
  旧 API 的 deprecated 包装不再使用。
- 没有必须迁移的新高优实现；`ParsedSvg::intrinsic_size` 仍是图标尺寸的后续候选。

**Q2：是否用了 GPUI 统一路径？**

- 剪贴板使用公开的 `ClipboardKind::Standard` API；scroll 使用新签名；
  测试使用新的显示 tick API，不再假设 `run_until_parked` 会绘制。
- 没有新增自有路径；8 个补丁仍全部需要，原因是这些能力上游仍缺失或仍为私有。

**Q3：旧缓存是否仍必要？**

- 上游没有改变图片/SVG/atlas 缓存语义；`dock_image` 桶缓存、`icons::artwork`、
  `file_icons` 预览/旋转缓存和 `view::image_cache` 的结论与上一轮相同，保留。
- 没有新增或删除缓存；长期优化项仍是 `icons::artwork` 与 `file_icons` 的重复
  PNG 编码。

### 门禁

- `cargo check --locked --offline --workspace`：通过。
- `cargo test --locked --offline --workspace`：通过（top-level lib 1299/198、
  `clarion-shell` 534/2、`clarion-settings` 25）。
- `cargo build --locked --offline --release -p clarion-shell -p clarion-settings`：
  构建通过（安装后需人工做 UI 冒烟）。


## 2026-12-24 同步（`f1443927` → `cdd4e3f8`）

- 旧 rev `f1443927…`；新 rev `cdd4e3f8a47e338e8a0f0142f8072668e9612cc6`（上游 main，
  2026-12-24）。tarball sha256 为
  `4c1bdd006df0f135b764ec51fc96f6b655bfc48d0e4a6862540d5d54a37c5942`；`flake.nix`
  使用同一份 SRI `sha256-TBvdAG3w8TW3ZOxR/Jb2tlW/xI0OSmhiVA1dVKN8WUI=`。
- 8 个补丁全部原样 apply；`BASE`、`flake.nix`、`AGENTS.md`、`docs/gpui-fork.md` 已同步。
- 上游调度器改用 Git 版 `Veykril/async-task`（`Cargo.lock` 已记录），并废弃通过
  `BackgroundExecutor` 驱动测试调度器；Clarion 当前测试使用新的 TestAppContext
  API，没有新增 deprecation warning。

### 三问结论

**Q1：上游实现是否更优？**

- SVG 按显示尺寸拟合、颜色取整、阴影圆角、字形亚像素定位等修复会直接改善 Shell
  的图标/文本观感，不需要 Clarion 写新代码；`SvgRenderer` 公开 API 稳定。
- `gpui_scheduler` 改为 Git `async-task`，并整理测试调度器边界；这是内部/测试基础
  设施，不是需要替换的业务实现。
- 没有必须迁移的新高优实现；`ParsedSvg::intrinsic_size` 仍是图标尺寸候选。

**Q2：是否用了 GPUI 统一路径？**

- 继续使用 `SvgRenderer`、`image` feature、GPUI 测试上下文；没有第二套渲染/解码
  路径。本次没有因放弃自有实现而删除代码。
- 8 个补丁仍全部需要；本次无补丁上下文修改。

**Q3：旧缓存是否仍必要？**

- 上游没有改变图片/SVG/atlas 缓存语义；`dock_image` 桶缓存、`icons::artwork`、
  `file_icons` 预览/旋转缓存、`view::image_cache` 结论不变。
- 没有新增或删除缓存；长期优化项（`icons::artwork`/`file_icons` 重复 PNG 编码）
  保留。

### 门禁

- `cargo check --locked --offline --workspace`：通过。
- `cargo test --locked --offline --workspace`：通过（top-level lib 1299/198、
  `clarion-shell` 534/2、`clarion-settings` 25）。
- release 构建/安装需要进行 UI 冒烟。


## 2026-12-29 同步（`cdd4e3f8` → `20a819b7`）

- 旧 rev `cdd4e3f8…`；新 rev `20a819b73dec78cdbbe7cdf08584f929d6a16b77`（上游 main，
  2026-12-29）。tarball sha256 为
  `67ae73717a3548a494c0f26e7fadcd39ad2334675a13eda1a7b631bf8fe35292`；`flake.nix`
  使用同一份 SRI `sha256-Z65zcXo1SKSUwPJuf63NOa0jNGdaE+2hp7Yxv4/jUpI=`。
- 8 个补丁原样 apply；`BASE`、`flake.nix`、`AGENTS.md`、`docs/gpui-fork.md` 已同步。
- 适配：`PathPromptOptions.starting_directory`（壁纸目录/文件选择器）、
  `TestAppContext::advance_clock`（替代 deprecated executor 扩展）、
  `VisualTestContext` 的可变借用。

### 三问结论

**Q1：上游实现是否更优？**

- `ObjectFit` 退化尺寸、窗口外 hover、远端 tooltip、SVG 显示尺寸、styled text
  字体覆盖、列表滚动等修复会直接改善 Shell 绘制/交互，不需要自有实现。
- `prompt_for_paths` 新增起始目录，Settings 已采用；这不仅修复编译，也让壁纸选择器
  从当前目录开始，优于旧的平台默认。
- 没有新的高优替代实现；8 个补丁仍需要。

**Q2：是否用了 GPUI 统一路径？**

- 路径选择使用新的 `starting_directory`，测试时钟使用 `TestAppContext::advance_clock`，
  视觉测试上下文按新借用规则使用；没有新增自有路径。
- 未修改补丁；没有新增 deprecated 调用。

**Q3：旧缓存是否仍必要？**

- 上游没有改变图片/SVG/atlas 缓存语义；`dock_image` 桶缓存、`icons::artwork`、
  `file_icons` 预览/旋转缓存、`view::image_cache` 结论不变。
- 没有新增或删除缓存；长期优化项不变。

### 门禁

- `cargo check --locked --offline --workspace`：通过。
- `cargo test --locked --offline --workspace`：通过（top-level lib 1303/198、
  `clarion-shell` 534/2、`clarion-settings` 25）。
