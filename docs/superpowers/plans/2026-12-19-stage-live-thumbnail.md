# 台前调度 live 缩略图映射 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rail 卡片和收纳/恢复飞行共用窗口的 live 客户端纹理，交接帧像素一致，不再有材质/纹理切换造成的接缝。

**Architecture:** 新增窗口纹理查询（`WindowTexture`）与带圆角遮罩的 live 卡片 mesh；`StageRailCard` 改为“窗口 id + plate/占位 + 几何”，窗口内容不再走整卡离屏纹理；plate/占位/拖放高亮变成按参数缓存的小四边形；最后删除 `CardTexture` 的窗口内容路径与末段纹理切换。

**Tech Stack:** Rust、Smithay（vendored `third_party/smithay`）、GLES/Vulkan 双渲染路径、clarion 的 `RenderTarget`/隐私规则。

**Spec:** `docs/superpowers/specs/2026-12-19-stage-live-thumbnail-design.md`

## Global Constraints

- 不运行 `cargo fmt`；仓库自带 `rustfmt.toml`。
- TDD：每个 Task 先写失败测试，再实现，再跑通。
- 每个 Task 提交前跑：`cargo test -p clarion --lib <filter>`；阶段收尾跑
  `cargo test --workspace`、`cargo test --locked -p clarion-shell`、`cargo build --locked`。
- 不 push、不安装 release，除非用户明确要求。
- 一律通过 `RenderTarget::ScreenCapture` 语义处理预览隐私；live 采样不得绕过
  `block-out-from`。
- 不改飞行时间/曲线：`outgoing_pose`、`flight_pose`、`return_pose`、
  `WORKSPACE_LANDING_HANDOFF`、`WORKSPACE_CARD_TEXTURE_SCALE` 的行为保持（后者在 Phase 2
  删除）。
- 禁止每帧 CPU 光栅化 plate/占位（`stack_plate_pixels` / `card_overlay_pixels`），必须缓存。

## Review Focus

1. 窗口 buffer 在 rail 打开期间 unmap/被回收：卡片不能崩溃、不能画旧内容，应只剩 plate/占位。
2. `block-out-from kind="hide"` 的窗口：live 采样路径不能把内容画进 rail/截图。
3. 竖窗口/非槽位宽高比：卡片和飞行都按内容矩形 letterbox，交接宽度不跳。
4. 多窗口 workspace：飞行残影 plate 与静态卡 plate 在交接帧重合。
5. rail 打开期间窗口新提交：卡片内容在一个刷新周期内更新（不依赖窗口 damage）。

---

### Task 1: 验证并封装 toplevel 纹理查询（spike + API）

**Files:**
- Modify: `src/scene/window_resources.rs`（新增纹理查询）
- Modify: `src/window/mapped.rs`（`Mapped::toplevel_texture`）
- Test: `src/tests/stage_render.rs` 或 `src/window/mapped.rs` 的 `#[cfg(test)]`

**Interfaces:**
- Consumes: `WaylandSurfaceRenderElement::from_surface`、`Mapped::toplevel()`
- Produces:
  ```rust
  pub(crate) struct ToplevelTexture<T> {
      pub(crate) texture: T,
      pub(crate) buffer_size: Size<i32, Logical>,
      pub(crate) view: smithay::wayland::compositor::SurfaceView,
  }
  impl Mapped {
      pub(crate) fn toplevel_texture<R: ClarionRenderer>(
          &self,
          renderer: &mut R,
      ) -> Option<ToplevelTexture<R::TextureId>>;
  }
  ```

- [ ] **Step 1: 写失败测试**

在 `src/window/mapped.rs` 的测试模块（或 `src/tests/stage_render.rs`）加：

```rust
#[test]
fn a_toplevel_resolves_its_live_texture() {
    let mut f = Fixture::new();
    f.init_gles_renderer();
    let client = f.add_client();
    let window = create_window(&mut f, client);
    let mapped = f
        .clarion()
        .layout
        .windows()
        .find(|(_, w)| w.core_id() == window)
        .map(|(_, w)| w.window.clone())
        .unwrap();
    let texture = f.clarion_state().backend.with_renderer(|renderer| match renderer {
        AnyRenderer::Gles(renderer) => mapped
            .toplevel_texture(renderer)
            .map(|t| (t.texture.size(), t.buffer_size)),
        _ => None,
    });
    assert!(texture.is_some(), "the toplevel exported a texture");
    let (size, logical) = texture.unwrap();
    assert!(size.w > 0 && size.h > 0);
    assert_eq!(
        (logical.w, logical.h),
        (window.width() as i32, window.height() as i32)
    );
}
```

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib a_toplevel_resolves -- --nocapture`
Expected: FAIL（`toplevel_texture` 不存在）。

- [ ] **Step 3: 实现**

在 `src/scene/window_resources.rs`（或 `mapped.rs`）加结构体，并在 `Mapped` 里用
`with_surface_tree_downward` 只取 toplevel 那一层的 `WaylandSurfaceRenderElement`：

```rust
pub(crate) struct ToplevelTexture<T> {
    pub(crate) texture: T,
    pub(crate) buffer_size: Size<i32, Logical>,
    pub(crate) view: SurfaceView,
}

impl Mapped {
    pub(crate) fn toplevel_texture<R: ClarionRenderer>(
        &self,
        renderer: &mut R,
    ) -> Option<ToplevelTexture<R::TextureId>> {
        let surface = self.toplevel().wl_surface();
        let mut found = None;
        with_surface_tree_downward(
            surface,
            Point::<f64, Physical>::from((0., 0.)),
            |_, _, _| TraversalAction::DoChildren(Point::from((0., 0.))),
            |surface, states, location| {
                if found.is_none() && surface == self.toplevel().wl_surface() {
                    if let Ok(Some(elem)) = WaylandSurfaceRenderElement::from_surface(
                        renderer,
                        surface,
                        states,
                        *location,
                        1.,
                        Kind::Unspecified,
                    ) {
                        found = Some(ToplevelTexture {
                            texture: elem.texture().texture().clone(),
                            buffer_size: elem.buffer_size(),
                            view: elem.view(),
                        });
                    }
                }
            },
            |_, _, _| true,
        );
        found
    }
}
```

若 `elem.texture().texture().clone()` 的类型不匹配（GLES/Vulkan 泛型差异），改为
`WaylandSurfaceTexture::texture()` 返回的 `R::TextureId` 直接克隆；这一步以编译器/测试为准，
必要时在 `third_party/smithay` 的 `WaylandSurfaceRenderElement` 上补一个
`pub fn texture_id(&self) -> &R::TextureId` 访问器（vendored 补丁，记录到
`third_party/smithay/clarion-smithay.patch`）。

- [ ] **Step 4: 跑测试确认通过**

Run: `cargo test -p clarion --lib a_toplevel_resolves`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/window/mapped.rs src/scene/window_resources.rs third_party/smithay/clarion-smithay.patch
git commit -m "feat(scene): expose a window's live toplevel texture"
```

---

### Task 2: 渲染器查询接口与隐私状态

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（新增 `WindowTextureSource`/`WindowTexture`）
- Modify: `src/layout/scene_source.rs` 或新建 `src/ui/stage_manager/thumbnails.rs`（lookup trait）
- Modify: `src/compositor.rs`（构造 lookup 并传入 plan/render）
- Modify: `src/scene/mod.rs`（`OutputScene` 增加 lookup）
- Test: `src/ui/stage_manager/tests.rs`

**Interfaces:**
- Consumes: Task 1 的 `Mapped::toplevel_texture`
- Produces:
  ```rust
  pub(crate) enum WindowTextureSource {
      Gles(GlesTexture),
      Vulkan(crate::render_helpers::vulkan::VulkanTexture),
  }
  pub(crate) struct WindowTexture {
      pub(crate) source: WindowTextureSource,
      pub(crate) used: Size<f64, smithay::utils::Buffer>,
      pub(crate) scale: f64,
  }
  #[derive(Clone, Copy, PartialEq)]
  pub(crate) enum CardPrivacy { Normal, Fill, Hide }
  pub(crate) trait StageThumbnailLookup {
      fn thumbnail(&self, core_id: u64) -> Option<WindowTexture>;
  }
  ```

- [ ] **Step 1: 写失败测试**

在 `src/ui/stage_manager/tests.rs`：

```rust
#[test]
fn a_thumbnail_reports_the_live_buffer_size() {
    let lookup = FakeThumbnails::new(1, size(800., 600.));
    let tex = lookup.texture(1).expect("window exists");
    assert_eq!(tex.used, size(800., 600.).to_buffer(1, Transform::Normal));
    assert!(lookup.texture(2).is_none());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_thumbnail_reports_privacy`
Expected: FAIL（类型不存在）。

- [ ] **Step 3: 实现接口与真实 lookup**

- 在 `src/ui/stage_manager/render.rs` 定义上述类型/trait。
- 在 `src/compositor.rs` 实现 `StageThumbnailLookup`（持有一个按 core id 找 `Mapped` 的
  回调 + `RenderTarget::ScreenCapture` 的隐私判定：`should_hide → Hide`、
  `should_block_out → Fill`、否则 `Normal`）。
- 把 lookup 塞进 `OutputScene`/`SceneUi`，供 `render_output` 使用；GLES 路径用
  `AnyRenderer` 的 match 调 `toplevel_texture`（GLES/Vulkan 两种 source）。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib a_thumbnail_reports_privacy`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/render.rs src/compositor.rs src/scene/mod.rs
git commit -m "feat(scene): expose live thumbnails with privacy state"
```

---

### Task 3: GLES mesh 的圆角遮罩

**Files:**
- Modify: `src/render_helpers/mesh.rs`（`MeshRenderElement` 增加 `corner_radius`/遮罩 uniform）
- Modify: `src/render_helpers/shaders`（GLES mesh fragment shader）
- Test: `src/render_helpers/mesh.rs` 的 `#[cfg(test)]`

**Interfaces:**
- Consumes: 现有 `MeshRenderElement::new`
- Produces: `MeshRenderElement::with_corner_radius(self, radius: f32) -> Self`（GLES/Vulkan 共用同一字段）

- [ ] **Step 1: 写失败测试**

在 mesh 测试里渲染一个 64×64 的纯色 quad，遮罩半径 16，读回四角像素：

```rust
#[test]
fn a_mesh_corner_radius_masks_the_quad_corners() {
    let (image, _) = render_mesh_quad(64, 64, 16.);
    let corner = pixel(&image, 0, 0);
    let center = pixel(&image, 32, 32);
    assert_eq!(corner[3], 0, "the rounded corner is transparent");
    assert!(center[3] > 250, "the centre is opaque");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_mesh_corner_radius`
Expected: FAIL（方法/参数不存在）。

- [ ] **Step 3: 实现 GLES 遮罩**

- `MeshRenderElement` 增加 `corner_radius: f32`（0 表示不遮罩）。
- GLES fragment shader 增加 uniform：`u_quad_size`（quad 的逻辑尺寸，来自 geometry）与
  `u_corner_radius`；用 UV*size 还原局部坐标，按 rounded-rect 距离场乘 alpha。
- `with_corner_radius` setter；`new` 默认 0。
- 遮罩只影响 alpha，不影响 UV/纹理。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib a_mesh_corner_radius`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/render_helpers/mesh.rs src/render_helpers/shaders
git commit -m "feat(render): rounded-corner mask for mesh quads"
```

---

### Task 4: Vulkan mesh 的圆角遮罩

**Files:**
- Modify: `src/render_helpers/vulkan/pipeline.rs`（mesh 顶点/推常量 + 片段 shader）
- Modify: `src/render_helpers/mesh.rs`（`new_vulkan` 传遮罩参数）
- Test: `src/tests/stage_render.rs`（native 渲染路径的角像素）

**Interfaces:**
- Consumes: Task 3 的 `corner_radius` 字段
- Produces: 同 `with_corner_radius`，native 路径行为一致

- [ ] **Step 1: 写失败测试**

在 `src/tests/stage_render.rs` 加 native 版本（复用该文件已有的 headless Vulkan 夹具）：

```rust
#[test]
fn native_mesh_corner_radius_masks_the_quad_corners() {
    let mut f = Fixture::new();
    // 与 Task 3 相同的 64×64 纯色 quad，native renderer，radius 16
    let image = render_native_mesh_quad(&mut f, 64, 64, 16.);
    assert_eq!(pixel(&image, 0, 0)[3], 0);
    assert!(pixel(&image, 32, 32)[3] > 250);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib native_mesh_corner_radius`
Expected: FAIL。

- [ ] **Step 3: 实现**

在 Vulkan mesh pipeline 的 push constants/uniform 里加 `quad_size` 与 `corner_radius`，
fragment shader 用同一套 rounded-rect SDF；`MeshRenderElement::new_vulkan` 增加参数并透传。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib native_mesh_corner_radius`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/render_helpers/vulkan src/render_helpers/mesh.rs
git commit -m "feat(render): rounded-corner mask for native mesh quads"
```

---

### Task 5: 卡片模型与 plan 改造

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（`StageRailCard`、plan 构造、`StageRailPlan`）
- Test: `src/ui/stage_manager/tests.rs`

**Interfaces:**
- Consumes: `stack_layout`、`card_content_rect`、`projected_content_rect`
- Produces:
  ```rust
  pub(crate) struct StageRailCard {
      pub(crate) core_id: u64,
      pub(crate) window: Option<u64>,     // 前层窗口
      pub(crate) members: Vec<u64>,
      pub(crate) front: Option<u64>,
      pub(crate) privacy: CardPrivacy,
      pub(crate) geometry: Rectangle<f64, Logical>,
      pub(crate) angle: f64,
      pub(crate) alpha: f32,
      pub(crate) plate: bool,
      pub(crate) drop_target: bool,
      pub(crate) interactive: bool,
  }
  ```
  删除 `texture_size`、`texture_radius`；`StageRailPlan` 不变。

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn a_workspace_card_carries_its_window_and_privacy() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let plan = {
        let clarion = f.clarion();
        clarion.stage_manager_ui.plan(
            &output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        )
    };
    let card = plan
        .cards
        .iter()
        .find(|card| card.window.is_some())
        .expect("a workspace card previews its focused window");
    assert!(card.window.is_some());
    assert_eq!(card.privacy, CardPrivacy::Normal);
    assert!(card.members.contains(&card.front.unwrap()));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_workspace_card_carries`
Expected: FAIL（字段不存在）。

- [ ] **Step 3: 实现**

- `StageRailCard` 换成上面的字段；所有构造点（workspace 卡、front flight、return、plate）
  设置 `window`/`privacy`（plate/占位为 `None`/`Normal`）。
- 删除 `texture_size`/`texture_radius` 的所有读写（渲染层在 Task 6 接上）。
- 保留 `members`/`front`/`plate`/`drop_target`/`interactive`。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib a_workspace_card_carries`；再跑
`cargo test -p clarion --lib stage`（旧测试可能因字段删除失败，随 Task 6/7 修）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/mod.rs src/ui/stage_manager/tests.rs
git commit -m "refactor(stage-manager): describe cards by window and privacy"
```

---

### Task 6: live 卡片渲染 + plate/占位/拖放缓存

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（`render_output`/`render_cards_gles`/`render_cards_native`）
- Modify: `src/ui/stage_manager/mod.rs`（plate/占位几何）
- Test: `src/tests/stage_manager_render.rs`

**Interfaces:**
- Consumes: Task 2 的 `StageThumbnailLookup`、Task 3/4 的 `MeshRenderElement::with_corner_radius`
- Produces: `render_output(..., thumbnails: &dyn StageThumbnailLookup, ...)`；
  `StageRailCard.window` 的窗口四边形 + 缓存的小四边形

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn a_card_without_a_texture_keeps_its_plates_only() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    // lookup 对目标窗口返回 None（模拟 buffer 未提交）
    let image = super::stage_render::pixels_without_thumbnail(&mut f, &output, source_focus());
    let card = card_geometry(&mut f, &output);
    assert!(!is_red(&pixel(&image, card_center(card))));
}

#[test]
fn a_card_draws_the_live_window_and_masks_its_corners() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    f.clarion().update_render_elements(None);
    f.clarion_complete_animations();
    let image = super::stage_render::pixels(&mut f, RenderTarget::Output);
    // 卡片中心是窗口的红色；槽位角是背景（遮罩）
    assert!(is_red(&pixel(&image, card_center(&f, &output))));
    assert!(!is_red(&pixel(&image, card_corner(&f, &output))));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_card_draws_the_live_window`
Expected: FAIL（渲染仍是离屏卡或字段缺失）。

测试辅助：`pixel(&image, (x, y))` 与 `is_red` 直接写成测试里的局部闭包（图片宽 1280、
scale 1），`card_geometry`/`card_center` 用 `plan()` 的 `card.geometry` 与
`card_angle`/`shear` 计算投影中心（参照现有 `a_hidden_window_leaves_an_empty_slot_in_the_rail_card`）。

- [ ] **Step 3: 实现**

- `render_cards_gles`/`native`：对每个 `StageRailCard`：
  - `window == Some(id)` 且 `privacy == Normal`：取 `thumbnails.thumbnail(id)`，有纹理则构建
    `MeshRenderElement`（live 源），`area/vertices` = `card_mesh_area_in(card, shear, content)`
    （content 由卡片的 `stack_layout`/`window` 尺寸算出，同现有 `projected_content_rect`），
    `with_corner_radius(tuning.radius)`。
  - `privacy == Fill`：画黑色四边形（`SolidColorRenderElement` 或一个 1×1 黑色纹理）在同一
    几何上，带圆角遮罩。
  - `privacy == Hide`：不画窗口四边形。
  - plate/占位/拖放：按 §6 的缓存绘制（见下）。
- 缓存：在 `StageManagerUi` 里加 `card_parts: RefCell<HashMap<CardPartKey, Rc<MemoryRenderBuffer>>>`，
  `CardPartKey { kind: Plate{count,index,opaque} | Placeholder | DropTarget, size: (w,h), radius: u32 }`；
  `stack_plate_pixels`/`card_overlay_pixels` 只在 miss 时调用。
- 删除 `CardTexture` 的窗口内容字段与 `collect_card_elements` 的窗口路径（plate 仍可用）。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage_manager_render`
Expected: PASS（含 Task 7 的交接测试前先只改单窗口场景）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/render.rs src/ui/stage_manager/mod.rs src/tests/stage_manager_render.rs
git commit -m "feat(stage-manager): render rail cards from live window textures"
```

---

### Task 7: 飞行/交接（同一张纹理）

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（flight/return 构造：`window`+`plates`）
- Modify: `src/ui/stage_manager/render.rs`（删除末段纹理切换/radius 逻辑）
- Modify: `src/compositor.rs`（`begin_*`/`update_render_elements` 不再依赖 `texture_size`）
- Test: `src/tests/stage_manager_render.rs`

**Interfaces:**
- Consumes: Task 5/6 的模型与渲染
- Produces: 飞行卡与接收卡使用同一 live 纹理/同一 content 投影

- [ ] **Step 1: 写失败测试（交接像素相等）**

```rust
#[test]
fn the_collect_handoff_is_pixel_identical() {
    // 复用 opening_an_empty_workspace... 的流程
    let before = pixels_at(&mut f, &output, fly_ms * 984 / 1000);
    let after = pixels_at(&mut f, &output, fly_ms * 986 / 1000);
    assert_eq!(before, after, "the flight and the static card agree");
}
```

同一个测试文件再补两个用例（复用现有 `a_portrait_window_keeps_its_aspect_inside_its_card`
和 `opening_an_empty_workspace...` 的夹具）：

```rust
#[test]
fn the_handoff_keeps_a_portrait_windows_aspect() {
    // 竖窗口：交接前后卡片的红色内容宽度一致（±1px）
}

#[test]
fn the_handoff_plate_quads_coincide() {
    // 多窗口：飞行残影 plate 的几何 == 静态卡 plate 的几何
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib the_collect_handoff_is_pixel_identical the_handoff_keeps_a_portrait`
Expected: FAIL（当前至少圆角/采样/几何有差异，或字段缺失）。

- [ ] **Step 3: 实现**

- 飞行卡：`window = Some(focused)`；plate 残影用同一 `stack_layout` 几何；
  删除 `WORKSPACE_CARD_TEXTURE_SCALE`、`texture_radius`、`rendered_content`、
  `StageRailCard.texture_size` 相关的 plan/渲染分支。
- 交接：`flight_landed` 时隐藏飞行卡、显示接收卡；两者窗口四边形同源同投影。
- 反向/恢复：`return_pose`/`flight_pose` 的几何不变，窗口用 live 纹理。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage`
Expected: PASS（含既有反向/hover/图标测试）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager src/compositor.rs src/tests/stage_manager_render.rs
git commit -m "feat(stage-manager): fly the live window quad into its card"
```

---

### Task 8: 隐私、占位与刷新节奏

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（Fill/Hide、占位绘制）
- Modify: `src/compositor.rs`（rail 周期重绘；`texture_interval_ms` 语义）
- Test: `src/tests/stage_render.rs`（隐藏窗口的 rail/截图）

**Interfaces:**
- Consumes: `CardPrivacy`、`StageThumbnailLookup`
- Produces: hide/fill 行为与现有 `block-out-from` 测试一致；rail 内容周期刷新

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn a_rail_card_updates_after_a_window_commit() {
    // 打开 rail，提交新的窗口缓冲区，推进一个 texture_interval_ms，
    // 断言卡片区域像素变成新颜色
}

#[test]
fn a_hidden_window_is_not_drawn_in_the_rail() {
    // 与现有 a_hidden_window_leaves_an_empty_slot_in_the_rail_card 相同场景
    // 断言卡片区域没有窗口颜色，只有占位/背景
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_hidden_window_is_not_drawn`
Expected: FAIL（live 采样绕过了隐私）。

- [ ] **Step 3: 实现**

- plan/渲染按 `CardPrivacy` 画 Fill 黑四边形 / 跳过 Hide。
- rail 打开时按 `texture_interval_ms` 安排一次 rail 区域重绘（窗口在 rail 里 stage-hidden，
  不能依赖窗口 damage）；`refresh_textures` 语义改为“本帧允许一次 rail 内容刷新”。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage_render`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/render.rs src/compositor.rs src/tests/stage_render.rs
git commit -m "feat(stage-manager): keep live rail thumbnails private and fresh"
```

---

### Task 9: 清理旧路径、文档与全量门禁

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（删除 `CardTexture`/`ensure_texture`/`collect_card_elements` 的窗口部分）
- Modify: `AGENTS.md`（台前调度 live 纹理段落）
- Modify: `docs/superpowers/specs/2026-12-19-stage-live-thumbnail-design.md`（落地后的偏差记录）
- Test: 全量

**Interfaces:**
- Consumes: 前 8 个 Task
- Produces: 无窗口内容离屏卡片；交接测试通过

- [ ] **Step 1: 写失败测试（旧路径不再被使用）**

```rust
#[test]
fn the_rail_no_longer_renders_offscreen_card_windows() {
    // 打开 rail，记录 CardTexture 数量/渲染次数（加一个 #[cfg(test)] 计数），断言为 0
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib the_rail_no_longer_renders`
Expected: FAIL（旧路径仍在）。

- [ ] **Step 3: 删除旧路径并为测试加计数**

删除 `CardTexture`、`ensure_texture`、`collect_card_elements` 的窗口/plate 合成、末段纹理
切换与 `WORKSPACE_CARD_TEXTURE_SCALE`；AGENTS 更新：
“卡片窗口内容来自 live 纹理；plate/占位缓存；圆角在 mesh 遮罩；交接无需纹理切换”。

- [ ] **Step 4: 全量门禁**

```bash
cargo test --workspace
cargo test --locked -p clarion-shell
cargo build --locked
```

Expected: clarion lib 全绿（记录新的 passed/ignored 基线）、shell 507/2、build 通过。

- [ ] **Step 5: 提交**

```bash
git add -A
git commit -m "refactor(stage-manager): drop the offscreen card window path"
```

---

## Self-Review

- Spec §4 模型 → Task 5；§5 API → Task 1/2；§5.2 遮罩 → Task 3/4；§6 合成/缓存 → Task 6；
  §7 飞行/交接 → Task 7；§8 隐私 + §7.3 刷新 → Task 8；§10 Phase 2/清理 → Task 9；
  §9 性能 → Task 6/9 的缓存与计数；§11 测试 → 各 Task 的测试 + Task 7/8/9 的像素/隐私/
  旧路径测试。
- 未覆盖：Phase 3（subsurface/mipmap）按 spec 明确留作后续，不在本计划内。
- 类型一致性：`WindowTexture`/`CardPrivacy`/`StageThumbnailLookup`/`with_corner_radius`
  在 Task 2/3/4/6 使用同一命名；`StageRailCard.window/privacy` 在 Task 5/6/7 一致。
