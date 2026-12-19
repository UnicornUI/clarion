# 台前调度：live 窗口缩略图映射（设计）

§§1-10 describe the pre-migration design; the shipped differences are in the “实现偏差（2026-12-19）” section at the end.

- 日期：2026-12-19
- 范围：Stage Manager rail 卡片的窗口内容、收纳/恢复飞行的窗口四边形、交接
- 状态：待审阅

## 1. 背景

现在 rail 卡片和飞行卡是两套纹理：

- 卡片：槽位尺寸的离屏合成纹理（窗口内容 + stack plate + 圆角裁剪 + 隐私占位），
  按 `workspace_card_key` 缓存（`src/ui/stage_manager/render.rs` 的 `CardTexture` /
  `collect_card_elements`）。
- 飞行：窗口快照纹理（窗口尺寸渲染，末段切到“内容 × 1.5”），按飞行姿态缩放
  （`StageRailCard.texture_size` / `texture_radius`）。

两者的几何、内容投影、圆角已经对齐到亚像素（`projected_content_rect`、
`WORKSPACE_CARD_TEXTURE_SCALE`、`rendered_content`），但它们是同一份窗口内容的**两次不同
渲染**：分辨率、边缘抗锯齿、圆角栅格都不同。交接帧即使几何完全一致，边缘仍会读出“不同
来源”的痕迹；继续调几何无法消除这一类差异。

## 2. 目标 / 非目标

目标：

- 收纳（collect）和恢复（restore）的窗口内容从第一帧到最终静态卡片使用**同一张纹理**，
  交接帧在构造上像素一致，不存在材质/纹理切换。
- 卡片内容实时反映窗口（client commit 后在一个周期内更新）。
- 保留隐私规则（`block-out-from` 的 `fill` / `hide`）、stack plate、空槽占位、
  拖放高亮、图标行、hover、反向/打断。
- 不再为每张 rail 卡片渲染窗口尺寸的离屏纹理；rail 打开时的内容刷新成本只与采样有关。

非目标：

- 不改变飞行的时间/曲线（`outgoing_pose`、`flight_pose`、`return_pose`、landing handoff
  常量都保持）。
- 不改变 rail 几何、hover、图标行、卡片的交互与命中。
- 不追求 subsurface/popup 的完整组合（列为 Phase 3）。
- 不做 live 视频的低延迟同步（rail 内容按周期刷新即可）。

## 3. 决策

共享源采用 **live 客户端纹理**（方案 A）：

- 卡片与飞行都采样窗口 **toplevel 表面的缓冲区纹理**（合成器已有的客户端纹理缓存），
  只有 transform/几何不同。
- 不为 rail 卡片新增窗口尺寸或缩略图尺寸的副本；离屏卡片纹理不再承担窗口内容。

备选（未采用）：

- 每窗口一张窗口分辨率的共享快照：飞行/卡片共用，但 rail 里每张卡保留一张窗口尺寸纹理，
  显存不可接受。
- 缩略图尺寸的共享快照：零切换，但飞行起始放大发糊。
- 继续两套纹理 + 精确对齐（现状）：分辨率/AA 差异无法用几何消除。

## 4. 数据模型

`StageRailCard`（`src/ui/stage_manager/mod.rs`）改为描述“要画什么”，不再携带窗口内容的
离屏纹理参数：

- `core_id: u64`：卡片身份（hover、命中、plan 记账）；plate/占位的小纹理按几何参数缓存，
  不再按它缓存窗口内容。
- `front: Option<u64>`：卡片前层窗口的 core id，**就是**采样 live 纹理的窗口；飞行卡/返回卡
  也用它（不新增 `window` 字段）。
- `members: Vec<u64>` / `workspace: Option<u64>`：保留，供图标行、命中、stack 布局、排序。
- `privacy: CardPrivacy`：`Normal` / `Fill` / `Hide`，由窗口规则 + 预览 target 在 plan 阶段决定。
- `geometry` / `angle` / `alpha`：不变。
- 删除/失去用途：`texture_size`（窗口内容）、`texture_radius`、`CardTexture.rendered_*`
  与 `WORKSPACE_CARD_TEXTURE_SCALE` 相关逻辑。
- `plate`（飞行残影/plate 层）保留，但它的纹理只是静态小 plate。

`StageRailPlan` 保持 `cards` / `icon_cards` / `alpha` 结构；`refresh_textures` 改为
“本帧是否允许刷新 rail 的 live 采样周期”（见 §7.3）。

## 5. 渲染器 API

### 5.1 窗口纹理查询

纹理查询挂在窗口本身（`src/window/mapped.rs`），**不**改布局的 `WindowLookup`：

```rust
pub(crate) struct ToplevelTexture<T> {
    pub(crate) texture: T,
    /// 表面 view 的逻辑尺寸
    pub(crate) buffer_size: Size<i32, Logical>,
    pub(crate) view: SurfaceView,
    pub(crate) transform: Transform,
    /// 表面提交计数（mesh damage）
    pub(crate) commit: CommitCounter,
}

impl Mapped {
    pub(crate) fn toplevel_texture<R: ClarionRenderer>(
        &self,
        renderer: &mut R,
    ) -> Option<ToplevelTexture<R::TextureId>>;
}
```

- 只取 **toplevel 表面**当前缓冲区的纹理句柄克隆；无 buffer、未映射、纹理已回收时返回
  `None`；`SolidColor`（单像素 buffer）也返回 `None`，让卡片走占位路径。
- 渲染层（`src/ui/stage_manager/render.rs`）拿现有的 `windows: &dyn WindowLookup<Mapped>`
  直接调它（`ToplevelTexture` 已含 `source/used/transform/commit`，不再包一层）；不需要新的
  对象安全 trait，也不需要 `OutputScene`/compositor 接线（`from_surface` 需要 `&mut Renderer`，
  对象安全 trait 做不到）。
- `privacy` 由 plan 通过窗口规则 + 预览 target 计算后放进 `StageRailCard.privacy`；
  纹理查询只负责“有没有内容”。

已确认（Phase 1 spike）：vendored Smithay 的 `WaylandSurfaceRenderElement::texture()`
返回公开枚举 `WaylandSurfaceTexture::Texture(R::TextureId)`，`Element` 提供
`current_commit()`/`transform()`，元素提供 `buffer_size()`/`view()`，因此不需要 vendored
补丁。

### 5.2 live 卡片 mesh

新增 `LiveCardMesh`（或给 `MeshRenderElement` 增加一种纹理来源），参数：

- `texture`：`WindowTexture` 的句柄；
- `used_texture_size`：用于 UV 换算（现有 `new`/`new_vulkan` 语义）；
- `area` + `vertices`：沿用 `card_mesh_area_in`（`src/ui/stage_manager/mesh.rs`），
  位置/角度/shear 与现在完全一致；
- `alpha`；
- `corner_radius`：**卡片平面（投影前）**的圆角半径（`StageRailTuning.radius`），在
  fragment shader 里做圆角遮罩，不再烘进纹理；
- `kind`。

GLES 与 Vulkan 两个路径都要支持。圆角遮罩用 **quad 的 UV 乘几何尺寸**（即卡片平面里的
逻辑坐标）做 rounded-rect SDF，半径取 `tuning.radius`（逻辑 px），与现有的
`rounded_rect_coverage` 判定一致。因为这个半径在卡片平面里恒定，飞行全程（窗口尺寸到卡片
尺寸）都不需要重烘纹理或补偿缩放；投影的 `cos/shear` 会像现在的卡片那样压缩它。遮罩只
作用于卡片外形，窗口内容自己的圆角仍在内容里。

## 6. 卡片合成

绘制顺序（前到后，与现有 scene pass 一致）：

1. 拖放高亮（`card_overlay_element` 的小纹理，仅拖放目标）。
2. 窗口四边形：`LiveCardMesh`（`privacy == Normal`）；`Fill` 时画纯黑四边形（不采样）；
   `Hide` 时跳过。
3. 前层 plate（多窗口卡片的 opaque 底板；在窗口后面，覆盖 stack plate 的缝隙）。
4. stack plate：`stack_plate_pixels` 的小纹理，按 `stack_layout` 的偏移各画一个四边形，
   与现在飞行残影/卡片 plate 完全相同的几何。
5. 空 workspace 占位（`card_overlay_pixels` 的小纹理）。

图标行仍是屏幕空间元素，逻辑不变。

性能约束：`stack_plate_pixels` / `card_overlay_pixels` 是 **CPU 光栅**，现在靠离屏卡片
只渲染一次。改为独立四边形后，plate/占位/拖放高亮必须按 `(尺寸, 半径, 类型, opaque)` 缓存
像素缓冲并复用，**禁止每帧重新栅格化**。

卡片命中/拖放命中仍用 `card_visual`（slot 的投影包围盒），与现在一致；窗口内容不参与命中。

## 7. 飞行 / 反向 / 交接

### 7.1 收纳（collect）

- 飞行卡就是 `StageRailCard { window: Some(focused), plates: ... }`：窗口四边形用 live
  纹理 + `outgoing_pose` 的几何/角度；plate 用同一套 `stack_layout` 几何作为尾随残影
  （现有的 `WORKSPACE_PLATE_*` 透明度/拖尾参数保留）。
- 整个飞行没有纹理切换、没有圆角重烘；圆角遮罩半径全程为 `tuning.radius`。
- 交接：接收卡在同一帧显示，窗口四边形与飞行卡是**同一张纹理、同一个 content 投影**；
  plate 四边形与飞行残影重合。像素级一致由构造保证。

### 7.2 恢复 / 反向

- 恢复：`flight_pose` 的几何/角度不变；窗口四边形用 live 纹理，从卡片的 content 投影
  放大到窗口矩形。
- 反向（点回来源卡）：`reverse_workspace_swap` / `return_pose` 不变；窗口四边形全程
  live 纹理，没有纹理复用问题（不再需要 `texture_size` 继承）。

### 7.3 刷新与生命周期

- rail 打开期间保留一个周期重绘（沿用 `texture_interval_ms` 语义，例如每 100ms 一次，
  每帧最多一次），用于让 live 内容变化反映到卡片；重绘只是重新采样，不产生离屏渲染。
- 窗口提交（commit）时，如果 rail 可见，可在下一帧安排 rail 区域重绘；窗口在 rail 中
  被 stage-hidden，不能依赖窗口自身的 damage 触发整输出重绘。
- 纹理在客户端 buffer 未提交/回收时 `texture()` 返回 `None`：该卡只画 plate/占位，
  不画窗口四边形；恢复后自动重新出现。
- 纹理的 scale/transform 在 mesh 的 UV 与尺寸换算里处理；输出 scale 变化无需重建纹理。

## 8. 隐私

- `block-out-from` 在 plan 阶段按窗口规则 + 预览 target 决定 `CardPrivacy`：
  - `fill`：该卡（以及飞行卡）的窗口位置画纯黑，不采样 live 纹理；
  - `hide`：不画窗口四边形，只保留 plate/占位；
  - 正常：采样 live 纹理。
- rail/飞行仍是 `RenderTarget::ScreenCapture` 语义（现有的预览路径），只是不再经过离屏
  卡片纹理；隐私决定不依赖渲染时的 target 过滤，避免 live 采样绕过规则。
- 截屏/录屏仍然只看到 `Fill`/`Hide` 的结果。

## 9. 性能与资源

- 删除每张卡片的窗口内容离屏渲染与缓存；rail 不再为窗口内容分配槽位尺寸纹理。
- 每帧成本 = 卡片数量的 textured quad 采样 + plate/占位的小纹理；GPU 采样成本与分辨率
  无关（bilinear 降采样）。
- plate/占位/拖放高亮的像素缓冲必须缓存（见 §6），不能回到之前“窗口尺寸下 CPU 光栅化
  plate”的卡顿。
- 显存：只保留客户端自己的缓冲区纹理（本来就在）+ plate/占位小纹理。
- 已知限制：无 mipmap 的降采样在高频内容（文字）上可能有轻微闪动；Phase 3 评估 mipmap
  或一次性的降采样快照（若做快照，必须保证飞行末段也用同一张，否则重新引入切换）。

## 10. 分期

- **Phase 1（渲染器与模型）**：`Mapped::toplevel_texture` / `WindowTexture<T>`、
  `LiveCardMesh`、圆角遮罩、隐私四边形；卡片/飞行模型改造；保留 plate/占位的小纹理。
- **Phase 2（移除旧路径）**：删除窗口内容的离屏卡片纹理、`texture_size`/`rendered_content`/
  最后一段纹理切换；交接、反向、hover、图标全部走新路径；像素级交接测试通过。
- **Phase 3（可选）**：toplevel 之外的 surface tree 逐元素用同一仿射绘制（subsurface/
  popup）、降采样过滤/mipmap、按 commit 的刷新优化。

## 11. 测试与验收

- 渲染级：收纳最后一帧与静态卡第一帧**像素相等**（同一个窗口、同一个 content 投影）。
- 渲染级：竖窗口/letterbox 保持比例；`fill` 为黑位、`hide` 为空槽；空槽占位、拖放高亮。
- 多窗口：plate 残影与卡片 plate 在交接帧重合。
- 反向/打断：返回飞行全程 live 纹理，落地无跳变。
- 纹理缺失：`texture()` 返回 `None` 时卡片只画 plate/占位，不崩溃。
- 性能：rail 打开期间不再有每卡的窗口内容离屏渲染（用计数/测试确保）。
- 既有门禁：`cargo test --workspace`、`cargo test -p clarion-shell`、`cargo build --locked`。

验收标准：

1. 收纳/恢复交接没有可见接缝（测试像素差为 0）。
2. 隐私、plate、占位、hover、图标、反向行为与现在一致。
3. rail 卡片内容随窗口更新（周期刷新），且没有窗口尺寸离屏纹理。

## 12. 风险 / 开放问题

- **纹理访问**：已确认 `WaylandSurfaceElement::texture()` 公开纹理句柄，无需 vendored
  补丁（见 §5.1）。
- **toplevel-only**：使用 subsurfaces 的客户端在缩略图里会缺子表面内容（Phase 3）。
- **纹理生命周期**：客户端 unmap/回收时的竞态；`texture()` 必须返回可安全采样的句柄，
  否则跳过。
- **降采样过滤**：文字/细线在卡片尺寸可能闪动；Phase 3 处理。
- **刷新节奏**：窗口在 rail 中被 stage-hidden，不能依赖其 damage；周期重绘的必要性要在
  Phase 1 实测（视频/时钟类窗口）。
- **原生渲染器**：`VulkanTexture` 句柄的克隆/生命周期与 mesh 的持有关系要确认。

## 13. 迁移 / 回滚

- Phase 1 先并行保留旧卡片路径（调试开关或内部分支），用像素测试对比新旧结果。
- Phase 2 删除旧路径；若要回滚，回退 Phase 2 的提交即可恢复离屏卡片（Phase 1 的渲染器
  能力可保留，不影响旧路径）。
- 文档：完成后同步 AGENTS 的台前调度段落（live 纹理、圆角遮罩、隐私、刷新节奏）。

## 实现偏差（2026-12-19）

- 没有 `StageThumbnailLookup` trait；卡片窗口纹理直接来自
  `Mapped::toplevel_texture`，返回 `ToplevelTexture<T> { source, view, buffer_size,
  transform, commit }`。UV 从 `view.src` 经 `Point::to_buffer` 生成；GLES 在纹理
  `is_y_inverted` 时单独翻转 V，native 路径交给 Vulkan 纹理标志。纯色单像素窗口使用
  缓存的 1×1 纹理，绝不按输出尺寸放大生成。
- plate/占位/拖放/fill part 由 `import_memory` 导入并按
  `(kind, physical size, radius, scale, color)` 缓存；每帧 generation 只退休未使用条目。
  `StageRailCard.texture_size` 已是 `slot_size`：workspace 卡取静止槽位，flight/return
  取当前 pose，ghost plate 取 `layout.card`；quad 以 `geometry/slot_size` 缩放。
- `card_pose` 返回 resting pose，飞行目标使用它。绘制 pose 在终点沿目标方向施加终端
  `WORKSPACE_LANDING_SNAP = 3.0px`，而 `flight_landed` 仍使用未吸附的 raw pose。
  交接验收为：内容矩形内缩 1.5px 后每通道误差 ≤8，中心 24×24 patch 精确相等，内容矩形
  外精确相等；1.5px AA 环不计入（两条独立浮点矩形路径在高对比边缘存在亚像素 coverage 差异）。
- 已知限制：GLES external（非 `TEXTURE_2D`）纹理目前按 2D 采样；subsurface 尚未合成进
  卡片（Phase 3）。

本实现使用 `Mapped::toplevel_texture` 的 live quad 与 mesh 圆角遮罩；part textures 由
`StageManagerUi` 按参数缓存并按 frame generation 退休。隐私在 plan 阶段按解析后的 front
和 `RenderTarget::ScreenCapture` 分类，`texture_interval_ms` 只触发重绘脉冲，不重建卡片内容。
# §§1-10 describe the pre-migration design; the shipped differences are in the “实现偏差（2026-12-19）” section at the end.
