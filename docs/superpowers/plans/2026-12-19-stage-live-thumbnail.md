# 台前调度 live 缩略图映射 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rail 卡片和收纳/恢复飞行共用窗口的 live 客户端纹理，交接帧像素一致，不再有材质/纹理切换造成的接缝。

**Architecture:** `Mapped::toplevel_texture` 暴露窗口表面的 live 纹理；`StageRailCard` 只描述“窗口 id + plate/占位 + 几何 + 隐私”，窗口内容由带圆角遮罩的 mesh 四边形直接采样该纹理；plate/占位/拖放高亮变成按参数缓存的小四边形；最后删除窗口尺寸的离屏卡片路径与末段纹理切换。

**Tech Stack:** Rust、Smithay（vendored `third_party/smithay`）、GLES/Vulkan 双渲染路径、clarion 的 `RenderTarget`/隐私规则。

**Spec:** `docs/superpowers/specs/2026-12-19-stage-live-thumbnail-design.md`

## Global Constraints

- 不运行 `cargo fmt`；仓库自带 `rustfmt.toml`。
- TDD：每个 Task 先写失败测试，再实现，再跑通。
- **每个 Task 提交时测试套件必须全绿。** 要删除的字段/类型先把引用它的测试迁移到新模型，再删；不允许“旧测试随下一个 Task 修”。
- 每个 Task 提交前跑 `cargo test -p clarion --lib <filter>`；阶段收尾跑
  `cargo test --workspace`、`cargo test --locked -p clarion-shell`、`cargo build --locked`。
- 不 push、不安装 release，除非用户明确要求。
- 一律通过 `RenderTarget::ScreenCapture` 语义处理 rail 预览的隐私；live 采样不得绕过
  `block-out-from`。
- 不改飞行时间/曲线：`outgoing_pose`、`flight_pose`、`return_pose`、
  `WORKSPACE_LANDING_HANDOFF` 的行为保持。`WORKSPACE_CARD_TEXTURE_SCALE` 只作为待删项存在。
- 不新增 `OutputScene`/`SceneUi`/`compositor` 的纹理查询管线：`render_output` 已经有
  `windows: &dyn WindowLookup<Mapped>`，纹理在本文件内按需构造。
- 禁止每帧 CPU 光栅化 plate/占位（`stack_plate_pixels` / `card_overlay_pixels`）；只允许
  按参数 miss 时生成一次并缓存导入后的 GPU 纹理。
- 不新增本 Task 用不到的 `pub(crate)` 类型/字段：`cargo build` 的 dead_code 警告也是噪音。
  只在真正被读取的那个 Task 里加（`ToplevelTexture::transform` 是唯一的临时例外，Task 6 删除
  它的 `#[allow(dead_code)]`）。
- Vulkan shader 改动必须用 `glslc --target-env=vulkan1.2` 重新生成并提交 `.spv`
  （`/usr/bin/glslc` 已安装）。

## Review Focus

1. 窗口 buffer 在 rail 打开期间 unmap/被回收：`toplevel_texture` 返回 `None`，卡片只剩
   plate/占位，不崩溃、不画旧内容。
2. `block-out-from kind="hide"` 的窗口：live 采样路径不能把内容画进 rail/截图；`fill` 画
   黑块且保留卡片圆角。
3. 竖窗口/非槽位宽高比：卡片和飞行都按内容矩形 letterbox，交接宽度不跳。
4. 多窗口 workspace：飞行残影 plate 与静态卡 plate 在交接帧重合。
5. 窗口在 rail 打开期间提交新内容：卡片在一个刷新脉冲内更新，不依赖窗口可见性产生的 damage。

---

### Task 1: 验证并封装 toplevel 纹理查询（spike + API）

**Files:**
- Modify: `src/window/mapped.rs`（`Mapped::toplevel_texture` + `ToplevelTexture`）
- Modify: `src/tests/client.rs`（真实 `wl_shm` 缓冲区 helper；rail 夹具只有单像素 buffer）
- Test: `src/tests/stage_manager_render.rs`（复用现有 rail 夹具）

**Interfaces:**
- Consumes: `WaylandSurfaceRenderElement::from_surface`、`Element::current_commit`、
  `Element::transform`、`Element::src`、`WaylandSurfaceTexture`、`Mapped::toplevel()`
- Produces:
  ```rust
  pub(crate) enum ToplevelTextureSource<T> {
      Texture(T),
      /// 单像素 buffer 的表面（`wp_single_pixel_buffer_v1`）：颜色本身就是要画的内容。
      Solid(Color32F),
  }

  pub(crate) struct ToplevelTexture<T> {
      pub(crate) source: ToplevelTextureSource<T>,
      /// 可见源区域，buffer 坐标；mesh 的 `used_texture_size = used`，
      /// UV 缩放 = `used / texture.size()`。等于 `Element::src().size`。
      pub(crate) used: Size<f64, Buffer>,
      pub(crate) transform: Transform,
      /// 表面提交计数；mesh 元素的 damage 依赖它。
      pub(crate) commit: CommitCounter,
  }

  impl Mapped {
      pub(crate) fn toplevel_texture<R: ClarionRenderer>(
          &self,
          renderer: &mut R,
      ) -> Option<ToplevelTexture<R::TextureId>>;
  }
  ```

  说明：卡片的平面尺寸来自 `Mapped::size()`（逻辑坐标），不来自纹理；`used` 只用于 UV，
  所以这里**没有**逻辑 `buffer_size` 字段。

- [ ] **Step 1: 写失败测试**

先给测试客户端加一个真实缓冲区 helper（`src/tests/client.rs`）。现有 `Window` 只有
`attach_new_buffer`（单像素 buffer），无法覆盖 `Texture` 分支：

```rust
// State: pub shm: Option<WlShm>; 在 registry handler 里 bind（照 spbm 的写法）。
// delegate_noop!(State: ignore WlShm);  delegate_noop!(State: ignore WlShmPool);

impl Window {
    /// 附加一个 w×h 的 ARGB8888 shm 缓冲区，整块填充 `argb`（native-endian u32）。
    pub fn attach_shm_buffer(&self, shm: &WlShm, w: u32, h: u32, argb: u32) {
        let stride = w * 4;
        let len = stride * h;
        let path = std::env::temp_dir().join(format!(
            "clarion-test-shm-{}-{}",
            std::process::id(),
            crate::utils::id::IdCounter::next(),
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        file.set_len(u64::from(len)).unwrap();
        let pixel = argb.to_ne_bytes();
        let bytes = pixel.repeat((w * h) as usize);
        use std::os::unix::fs::FileExt as _;
        file.write_all_at(&bytes, 0).unwrap();
        use std::os::fd::AsFd as _;
        let pool = shm.create_pool(file.as_fd(), len as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &self.qh,
            (),
        );
        pool.destroy();
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, w as i32, h as i32);
    }
}
```

（`IdCounter` 只是取唯一后缀的现成工具；若签名不同，用进程 id + 原子计数即可。
`get_or_insert` 的 shm 绑定照 `color_management_native.rs:242`。）

然后加两个测试：

```rust
#[test]
fn a_toplevel_resolves_its_live_texture() {
    use smithay::backend::renderer::Texture as _;
    use crate::render_helpers::renderer::AnyRenderer;
    use crate::window::mapped::ToplevelTextureSource;

    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let mapped = f
        .clarion()
        .layout
        .windows()
        .next()
        .map(|(_, window)| window.window.clone())
        .unwrap();
    // 1) rail 夹具的窗口是单像素 buffer：颜色就是内容。
    let solid = f
        .clarion_state()
        .backend
        .with_renderer(|renderer| match renderer {
            AnyRenderer::Gles(renderer) => mapped
                .toplevel_texture(renderer)
                .map(|t| (t.source, t.commit)),
            AnyRenderer::Native(_) => None,
        })
        .unwrap()
        .expect("the toplevel exports a source");
    match solid.0 {
        ToplevelTextureSource::Solid(color) => {
            assert!(color.r() > 0.5 && color.g() < 0.1 && color.b() < 0.1)
        }
        ToplevelTextureSource::Texture(_) => panic!("the fixture window is a solid color"),
    }

    // 2) 真实 shm 缓冲区：纹理尺寸 = 缓冲区尺寸，used 覆盖全缓冲区。
    let client = f.add_client();
    let shm = f.client(client).state.shm.clone().expect("wl_shm is bound");
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.ack_last();
    window.attach_shm_buffer(&shm, 64, 40, 0xff00_00ff); // ARGB8888: 不透明红
    window.commit();
    f.double_roundtrip(client);
    let mapped = f
        .clarion()
        .layout
        .windows()
        .find(|(_, window)| window.core_id() == surface.id().protocol_id() as u64)
        .map(|(_, window)| window.window.clone())
        .or_else(|| f.clarion().layout.windows().last().map(|(_, w)| w.window.clone()))
        .unwrap();
    let (size, used, _commit) = f
        .clarion_state()
        .backend
        .with_renderer(|renderer| match renderer {
            AnyRenderer::Gles(renderer) => mapped.toplevel_texture(renderer).map(|t| match t.source {
                ToplevelTextureSource::Texture(texture) => (texture.size(), t.used, t.commit),
                ToplevelTextureSource::Solid(_) => panic!("the shm window is a real texture"),
            }),
            AnyRenderer::Native(_) => None,
        })
        .unwrap()
        .unwrap();
    assert_eq!((size.w, size.h), (64, 40));
    assert_eq!((used.w, used.h), (64.0, 40.0));
}
```

夹具细节以编译器和实际状态为准（例如 `surface.id()` 的取法、窗口查找方式）；**不要**为了
省事删掉 `Texture` 分支的断言。

- [ ] **Step 2: 跑测试确认失败**

Run: `cargo test -p clarion --lib a_toplevel_resolves_its_live_texture -- --nocapture`
Expected: FAIL（`toplevel_texture` 不存在）。

- [ ] **Step 3: 实现**

在 `src/window/mapped.rs`：

```rust
pub(crate) enum ToplevelTextureSource<T> {
    Texture(T),
    Solid(Color32F),
}

pub(crate) struct ToplevelTexture<T> {
    pub(crate) source: ToplevelTextureSource<T>,
    pub(crate) used: Size<f64, Buffer>,
    pub(crate) transform: Transform,
    pub(crate) commit: CommitCounter,
}

impl Mapped {
    pub(crate) fn toplevel_texture<R: ClarionRenderer>(
        &self,
        renderer: &mut R,
    ) -> Option<ToplevelTexture<R::TextureId>> {
        let toplevel = self.toplevel().wl_surface();
        let mut found = None;
        with_surface_tree_downward(
            toplevel,
            Point::<f64, Physical>::from((0., 0.)),
            |_, _, _| TraversalAction::DoChildren(Point::from((0., 0.))),
            |surface, states, location| {
                if found.is_none() && surface == toplevel {
                    if let Ok(Some(elem)) = WaylandSurfaceRenderElement::<R>::from_surface(
                        renderer,
                        surface,
                        states,
                        *location,
                        1.,
                        Kind::Unspecified,
                    ) {
                        let source = match elem.texture() {
                            WaylandSurfaceTexture::Texture(texture) => {
                                ToplevelTextureSource::Texture(texture.clone())
                            }
                            WaylandSurfaceTexture::SolidColor(color) => {
                                ToplevelTextureSource::Solid(*color)
                            }
                        };
                        found = Some(ToplevelTexture {
                            source,
                            used: elem.src().size,
                            transform: elem.transform(),
                            commit: elem.current_commit(),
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

要点：
- 只取 toplevel 那一层，不遍历 subsurface（Phase 3 才做）。
- 单像素 buffer 走 `Solid`，Task 6 用缓存的 1×1 纹理画同样带圆角的四边形（测试夹具就是
  单像素窗口，不能返回 `None`）。
- `used = elem.src().size`（buffer 坐标）；卡片的平面尺寸用 `Mapped::size()`，两者不要混。
- `from_surface` 内部会 `import_surface`，所以对 rail 中未绘制的窗口也会按需导入。
- 若 `WaylandSurfaceTexture`/`Element::src` 的访问器缺失，才在 vendored Smithay 补只读访问器，
  并同步 `third_party/smithay/clarion-smithay.patch` 与
  `python3 -m pytest -q scripts/test_vendor_records.py`。

- [ ] **Step 4: 跑测试确认通过**

Run: `cargo test -p clarion --lib a_toplevel_resolves_its_live_texture`
Expected: PASS。再跑 `cargo test -p clarion --lib stage_manager_render` 保持全绿
（新增的 shm helper 不应改变既有夹具行为）。

- [ ] **Step 5: 提交**

```bash
git add src/window/mapped.rs src/tests/client.rs src/tests/stage_manager_render.rs
git commit -m "feat(scene): expose a window's live toplevel texture"
```

---

### Task 2: 隐私分类与纹理描述类型

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（`CardPrivacy`、`card_privacy`）
- Test: `src/ui/stage_manager/tests.rs`

**Interfaces:**
- Consumes: `RenderTarget::should_block_out` / `should_hide`、`clarion_config::BlockOutFrom`
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub(crate) enum CardPrivacy { Normal, Fill, Hide }

  pub(crate) fn card_privacy(
      rule: Option<BlockOutFrom>,
      target: RenderTarget,
  ) -> CardPrivacy;
  ```

  `WindowTexture<T>` 不再单独定义：Task 1 的 `ToplevelTexture<T>` 已经带了
  `source/used/transform/commit`，Task 6 直接使用它。

- [ ] **Step 1: 写失败测试**

在 `src/ui/stage_manager/tests.rs`：

```rust
#[test]
fn card_privacy_follows_the_block_out_rule_and_the_target() {
    use clarion_config::{BlockOutFrom, BlockOutTarget};
    use crate::render_helpers::RenderTarget;

    assert_eq!(card_privacy(None, RenderTarget::ScreenCapture), CardPrivacy::Normal);

    let fill = Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture));
    assert_eq!(card_privacy(fill, RenderTarget::ScreenCapture), CardPrivacy::Fill);
    assert_eq!(card_privacy(fill, RenderTarget::Output), CardPrivacy::Normal);

    let hide = Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture));
    assert_eq!(card_privacy(hide, RenderTarget::ScreenCapture), CardPrivacy::Hide);

    let screencast = Some(BlockOutFrom::fill(BlockOutTarget::Screencast));
    assert_eq!(
        card_privacy(screencast, RenderTarget::ScreenCapture),
        CardPrivacy::Normal
    );
    assert_eq!(card_privacy(screencast, RenderTarget::Screencast), CardPrivacy::Fill);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib card_privacy_follows`
Expected: FAIL（类型/函数不存在）。

- [ ] **Step 3: 实现**

- `card_privacy` 就是 `if target.should_hide(rule) { Hide } else if target.should_block_out(rule) { Fill } else { Normal }`。
- 不需要 trait、不需要 `OutputScene` 字段：Task 6 在 `render_cards_gles/native` 里用现有的
  `windows: &dyn WindowLookup<Mapped>` 调 `toplevel_texture`。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib card_privacy_follows`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/mod.rs src/ui/stage_manager/tests.rs
git commit -m "feat(stage-manager): classify card preview privacy"
```

---

### Task 3: GLES mesh 的圆角遮罩

**Files:**
- Modify: `src/render_helpers/mesh.rs`（`corner_radius`/`corner_plane` 字段 + setter；
  `MeshProgram::compile` 里查新 uniform）
- Modify: `src/render_helpers/shaders/mesh.vert`、`mesh.frag`
- Test: `src/tests/mesh_render.rs`（新文件）+ `src/tests/mod.rs` 注册

**Interfaces:**
- Consumes: 现有 `MeshRenderElement::new`
- Produces:
  ```rust
  impl MeshRenderElement {
      /// `radius` 与 `plane` 都在卡片平面（投影前）的逻辑坐标里。
      /// 遮罩只影响 alpha，0 表示不遮罩。
      pub fn with_corner_radius(self, radius: f32, plane: Size<f64, Logical>) -> Self;
  }
  ```

- [ ] **Step 1: 写失败测试**

`src/tests/mesh_render.rs`（用 `Fixture::init_gles_renderer` + `render_to_vec`，尺寸 64×64、
scale 1；纯红 1×1 可复用 `MemoryRenderBuffer` 导入的纹理，或直接用 `MemoryRenderBufferRenderElement`
之外的现有 helper；实现时可写成测试内的局部 helper）：

```rust
#[test]
fn a_mesh_corner_radius_masks_the_quad_corners() {
    let (image, width) = render_solid_mesh_quad(64, 64, 16.);
    let pixel = |x: usize, y: usize| {
        let offset = (y * width + x) * 4;
        image[offset..offset + 4].to_vec()
    };
    assert_eq!(pixel(0, 0)[3], 0, "the rounded corner is transparent");
    assert_eq!(pixel(63, 0)[3], 0);
    assert!(pixel(32, 32)[3] > 250, "the centre is opaque");
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_mesh_corner_radius_masks`
Expected: FAIL（`with_corner_radius` 不存在）。

- [ ] **Step 3: 实现 GLES 遮罩**

- 顶点 shader 增加 `varying vec2 clarion_v_pos;`，值为 `position`（单位方坐标）。
- 片段 shader 增加 `uniform vec2 quad_size; uniform float corner_radius;`，用
  `p = clarion_v_pos * quad_size` 做 rounded-rect SDF，乘到 `gl_FragColor` 的
  **premultiplied alpha** 上（rgb 与 a 同时乘 mask）。
- `MeshRenderElement` 增加 `corner_radius: f32`、`corner_plane: [f32; 2]`；`new`/`new_vulkan`
  默认 0；setter 写入。
- 注意 `geometry()` 返回的是投影后的包围盒，**不能**拿它当 `quad_size`；尺寸必须来自
  `with_corner_radius` 的 `plane` 参数。
- 遮罩在 damage 裁剪之后生效，因此部分重绘的边界也不会出现硬边。
- 现有 elastic-window / workspace-cube 的 mesh 元素 radius 恒为 0，必须走“不遮罩”分支，
  不能改变它们的采样/alpha（可用现成的 cube/mesh 测试确认）。
- 测试里构造纹理最直接的方式：`GlesRenderer::import_memory(&bytes, Fourcc::Argb8888,
  (w, h), false)`（`ImportMem`，`ClarionRenderer` 已包含），取 `texture().clone()`。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib a_mesh_corner_radius_masks`
Expected: PASS。

- [ ] **Step 5: 提交**

```bash
git add src/render_helpers/mesh.rs src/render_helpers/shaders src/tests/mesh_render.rs src/tests/mod.rs
git commit -m "feat(render): rounded-corner mask for mesh quads"
```

---

### Task 4: Vulkan mesh 的圆角遮罩

**Files:**
- Modify: `src/render_helpers/vulkan/pipeline.rs`（`MeshPushConstants` + 常量）
- Modify: `src/render_helpers/vulkan/native.rs`（`draw_mesh` 传 `quad_size`/`corner_radius`）
- Modify: `src/render_helpers/vulkan/shaders/mesh.vert`、`mesh.frag` 及重新生成的 `.spv`
- Modify: `src/render_helpers/mesh.rs`（`new_vulkan` 透传字段）
- Test: `src/tests/mesh_render.rs`（native 分支）

**Interfaces:**
- Consumes: Task 3 的 `corner_radius`/`corner_plane` 字段
- Produces: 与 GLES 相同的 `with_corner_radius` 行为（native 路径）

- [ ] **Step 1: 写失败测试**

在 `src/tests/mesh_render.rs` 加 native 版本，夹具照抄
`src/tests/capture_screenshot.rs::fixture` 的 native 分支（需要 `CLARION_VULKAN_TEST_NODE`；
不是 native 时 `eprintln!` 后返回，保持与现有 native 测试一致的跳过方式）：

```rust
#[test]
fn native_mesh_corner_radius_masks_the_quad_corners() {
    let Some(mut f) = native_fixture() else {
        eprintln!("SKIP: no Vulkan test node");
        return;
    };
    let (image, width) = render_native_solid_mesh_quad(&mut f, 64, 64, 16.);
    let pixel = |x: usize, y: usize| {
        let offset = (y * width + x) * 4;
        image[offset..offset + 4].to_vec()
    };
    assert_eq!(pixel(0, 0)[3], 0);
    assert!(pixel(32, 32)[3] > 250);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib native_mesh_corner_radius_masks`
Expected: FAIL（push constant/HLSL 参数缺失，或 `.spv` 未更新）。

- [ ] **Step 3: 实现**

- `MeshPushConstants` 末尾追加 `quad_size: [f32; 2]`、`corner_radius: f32`（Rust `repr(C)`
  偏移 80/88，总 92 字节；GLSL push-constant block 必须同序，vec2 对齐 8）。
- `mesh.vert` 增加 `out vec2 out_pos`（= `in_position`）。native 路径的
  `MeshGpuVertex.position` **本来就是 0..1 单位坐标**（`draw_mesh` 用矩阵映射到 dst），
  所以不需要像 GLES 那样复制顶点属性；不要在 Vulkan 顶点格式里加字段。
- `mesh.frag` 增加同款 SDF，并沿用 GLES 的高精度分支
  （`GL_FRAGMENT_PRECISION_HIGH` / `highp`），`corner_radius == 0` 不遮罩。
- `glslc --target-env=vulkan1.2 -fshader-stage=vert ...` 重新生成两个 `.spv` 并提交。
- `NativeRenderer::draw_mesh` 增加 `quad_size`/`corner_radius` 参数，`MeshRenderElement`
  的 native `draw` 传入；`y_inverted` 逻辑不变。
- push constant range 已按 `QuadPushConstants` 申请（更大），无需改布局。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib native_mesh_corner_radius_masks`
Expected: PASS（有 Vulkan 节点时；否则打印跳过）。

- [ ] **Step 5: 提交**

```bash
git add src/render_helpers/vulkan src/render_helpers/mesh.rs src/tests/mesh_render.rs
git commit -m "feat(render): rounded-corner mask for native mesh quads"
```

---

### Task 5: 卡片模型记录隐私

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（`StageRailCard.privacy` + 所有构造点）
- Test: `src/tests/stage_manager_render.rs`（复用 `setup_workspace_rail_with` 的规则夹具）

**Interfaces:**
- Consumes: Task 2 的 `card_privacy`/`CardPrivacy`
- Produces: `StageRailCard.privacy: CardPrivacy`；**保留** `core_id`/`workspace`/`members`/
  `front`/`texture_size`/`texture_radius`（后两者在 Task 7 删除）。`front` 就是卡片前层窗口
  的 core id，不新增 `window` 字段。

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn a_workspace_card_records_its_preview_privacy() {
    use crate::ui::stage_manager::CardPrivacy;

    let plan_privacy = |f: &mut Fixture, output: &Output| {
        let clarion = f.clarion();
        let plan = clarion.stage_manager_ui.plan(
            output,
            &clarion.layout,
            clarion.config.borrow().animations.off,
        );
        plan.cards
            .into_iter()
            .find(|card| card.workspace.is_some() && card.front.is_some())
            .expect("an inactive workspace previews its focused window")
            .privacy
    };

    let mut normal = setup_workspace_rail();
    let output = normal.clarion_output(1);
    assert_eq!(plan_privacy(&mut normal, &output), CardPrivacy::Normal);

    let mut hidden = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = hidden.clarion_output(1);
    assert_eq!(plan_privacy(&mut hidden, &output), CardPrivacy::Hide);

    let mut filled = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = filled.clarion_output(1);
    assert_eq!(plan_privacy(&mut filled, &output), CardPrivacy::Fill);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_workspace_card_records_its_preview_privacy`
Expected: FAIL（`privacy` 字段不存在）。

- [ ] **Step 3: 实现**

- `StageRailCard` 增加 `privacy: CardPrivacy`。
- `plan_workspaces` 里按 `layout.windows()` 找 `front` 的 `Mapped`，用
  `card_privacy(mapped.rules().block_out_from, RenderTarget::ScreenCapture)`（rail 预览固定走
  capture 语义）填 `privacy`；找不到窗口时 `Normal`。
- 飞行卡、plate 卡、ghost 卡：飞行卡取前层窗口的规则；plate/占位 `Normal`。
- 不删除任何现有字段；现有 `texture_size`/`texture_radius` 测试保持通过。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib a_workspace_card_records_its_preview_privacy`；再跑
`cargo test -p clarion --lib stage`，必须全绿。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager/mod.rs src/tests/stage_manager_render.rs
git commit -m "feat(stage-manager): record card preview privacy in the plan"
```

---

### Task 6: live 卡片渲染 + plate/占位/拖放缓存

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（`render_cards_gles`/`render_cards_native`、part 缓存）
- Modify: `src/ui/stage_manager/mod.rs`（`CardParts` 纯几何）
- Test: `src/ui/stage_manager/tests.rs`（纯 helper）、`src/tests/stage_manager_render.rs`（像素）、
  `src/tests/client.rs`（把 shm helper 扩成可传像素）

**Interfaces:**
- Consumes: Task 1 的 `Mapped::toplevel_texture`/`ToplevelTextureSource`、Task 2 的隐私、Task 3/4 的
  `with_corner_radius`、现有 `stack_layout`/`card_mesh_area_in`
- Produces:
  ```rust
  /// 卡片前层窗口在卡片平面里的矩形（未投影）；没有窗口/尺寸非法时为 None。
  pub(crate) fn card_window_rect(
      slot: Size<f64, Logical>,
      window: Size<f64, Logical>,
      members: usize,
  ) -> Option<Rectangle<f64, Logical>>;

  /// 窗口之外的四边形状，按场景顺序（front-to-back）给出。
  #[derive(Debug, Clone, Default, PartialEq)]
  pub(crate) struct CardParts {
      pub(crate) drop_target: Option<Rectangle<f64, Logical>>,
      /// 分组卡片里紧贴窗口背后的不透明底板。
      pub(crate) front_plate: Option<Rectangle<f64, Logical>>,
      /// 分组卡片后面 0.5 透明的板。
      pub(crate) plates: Vec<Rectangle<f64, Logical>>,
      /// 空槽占位（members == 0）。
      pub(crate) placeholder: Option<Rectangle<f64, Logical>>,
  }

  pub(crate) fn card_parts(
      slot: Size<f64, Logical>,
      window: Size<f64, Logical>,
      members: usize,
      drop_target: bool,
  ) -> CardParts;
  ```

- [ ] **Step 1: 写失败测试**

纯 helper（`src/ui/stage_manager/tests.rs`）：

```rust
#[test]
fn card_parts_match_the_stack_layout() {
    let slot = size(320., 200.);
    let window = size(800., 600.);
    let single = card_window_rect(slot, window, 1).unwrap();
    assert!(single.size.w <= slot.w && single.size.h <= slot.h);
    let parts = card_parts(slot, window, 1, false);
    assert!(parts.front_plate.is_none() && parts.plates.is_empty());
    assert!(parts.placeholder.is_none());

    let parts = card_parts(slot, window, 3, false);
    assert!(parts.front_plate.is_some());
    assert_eq!(parts.plates.len(), 1);

    let empty = card_parts(slot, size(0., 0.), 0, true);
    assert!(empty.placeholder.is_some());
    assert!(empty.drop_target.is_some());
    assert!(card_window_rect(slot, size(0., 0.), 0).is_none());
}
```

像素（`src/tests/stage_manager_render.rs`，复用 `resting_source_card_center` / `at` / `is_red`）：

```rust
#[test]
fn a_card_draws_the_live_window() {
    let mut f = setup_workspace_rail();
    let output = f.clarion_output(1);
    let center = resting_source_card_center(&mut f, &output);
    let image = super::stage_render::pixels(&mut f, RenderTarget::Output);
    assert!(is_red(&at(&image, center)), "the card samples its window: {:?}", at(&image, center));
}
```

再补一个**真实 shm 纹理**的用例（rail 夹具的窗口是单像素，必须另有 Texture 路径的渲染覆盖）：
把一个 64×48 的 shm 窗口（上半红、下半绿）移进非活动 workspace，渲染后断言卡片中心上方偏红、
下方偏绿——同时验证 live 纹理采样和 UV 方向（上下不颠倒）。

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib card_parts_match_the_stack_layout a_card_draws_the_live_window`
Expected: FAIL（helper 不存在；卡片仍走离屏纹理）。

- [ ] **Step 3: 实现**

- `card_window_rect` = `stack_layout(slot, window, members)` 的 `card_rect(0)`；窗口尺寸来自
  `windows.window(front).size()`（与 `card_content_rect` 同一 letterbox）。
- `card_parts`：`members == 0` → 占位；`members == 1` → 只有可选拖放高亮；`members >= 2` →
  `front_plate = card_rect(0)`、`plates = card_rect(1..count)`；`drop_target` 追加全槽位高亮。
- 每张卡的场景顺序（先推 = 更靠前）：`drop_target` → 窗口四边形 → `front_plate` →
  `plates` → 占位。`card.plate == true` 的飞行残影只画一个 0.5 透明的板，覆盖整个
  `card.geometry.size`（不套 `stack_layout`）。
- 窗口四边形：`privacy == Normal` 且 `front` 有窗口且 `toplevel_texture` 返回 `Some` →
  `MeshRenderElement`，`area/vertices = card_mesh_area_in(card, shear, window_rect)`，
  `used_texture_size = t.used`，`with_corner_radius(tuning.radius, window_rect.size)`。
  - `ToplevelTextureSource::Solid(color)`：按颜色缓存一张 1×1 预乘 RGBA8 纹理，走同一条
    mesh（颜色不随透视变化，但圆角遮罩要保留）。
  - `Fill`：同几何 + 缓存的黑 1×1 纹理；`Hide`：不画窗口四边形。
  - `Normal` 但纹理缺失：不画窗口四边形。
- 单成员卡（`members <= 1`）在 `Hide`、纹理缺失或 `front` 找不到时画占位，而不是留一个透明洞；
  分组卡只丢窗口内容，plate 仍画。
- part 纹理缓存：`StageManagerUi` 里 `RefCell<HashMap<PartKey, PartTexture>>`，
  `PartKey { part, size_px, radius_px, scale, color }`；miss 时调用
  `stack_plate_pixels`/`card_overlay_pixels` 一次，再
  `renderer.import_memory(&bytes, Fourcc::Argb8888, size, false)` 存下纹理句柄
  （GLES 与 native 各一份 `Option`）。rail 隐藏且无飞行卡时清空。
- 元素 id 必须跨帧稳定：`StageManagerUi` 里按 `(card.core_id, kind)` 缓存 `Id`，
  **不要**每帧 `Id::new()`；否则 damage tracker 会认为所有四边形每帧都是新的，rail 每帧全量
  重绘。commit 用窗口纹理的 `commit`（plate/占位用 `CommitCounter::default()`）。
- `render_cards_flat` 不动（无 mesh 时 `mapped.render_normal` 已经按 ScreenCapture 语义处理
  隐私）。
- 删除 `render_cards_gles/native` 里的 `ensure_texture`/`CardTexture` 窗口内容路径。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage_manager_render`
Expected: PASS（含既有 hover/图标/竖窗口/hide 测试）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager src/tests/stage_manager_render.rs src/tests/client.rs
git commit -m "feat(stage-manager): render rail cards from live window textures"
```

---

### Task 7: 飞行/交接（同一张纹理）与旧字段清理

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（字段重命名/删除、near-card 块）
- Modify: `src/ui/stage_manager/render.rs`（如有 `texture_size` 引用）
- Modify: `src/compositor.rs`（若仍引用 `texture_size`）
- Test: `src/tests/stage_manager_render.rs`（含现有 `texture_size`/`texture_radius` 断言）、
  `src/ui/stage_manager/tests.rs`

**Interfaces:**
- Consumes: Task 6 的 live 卡片渲染与 `texture_size` 的“光栅参考尺寸”语义
- Produces:
  - `StageRailCard.texture_size` **重命名为 `slot_size`**（Task 6 已依赖它做 hover/flight 的
    固定光栅尺寸；语义：workspace 卡=静止槽位，flight/return 卡=当前姿态，plate 残影=
    `layout.card`）。不要删除它，否则 hover 会重新逐帧光栅化。
  - 删除 `StageRailCard.texture_radius`、`WorkspaceFlight.texture_size`、
    `WORKSPACE_CARD_TEXTURE_SCALE` 与 `plan_workspaces` 里“近卡切换到内容×1.5 纹理”的整段
    （包括 `let _ = texture_size;`）。
  - 飞行卡与接收卡共用同一 `front` 的 live 纹理与同一 `content` 投影。

- [ ] **Step 1: 写失败测试**

1）结构级（首选，确定性）——`the_collect_handoff_reuses_the_same_window_quad`：按 ~16ms
步进时钟，直到 flight 卡消失；用**最后一个真正画出 flight 卡的帧**与第一个落地帧比较：
`front` 相同、两块 `area` 的 loc/size 相等（吸附后应为 0 差）。复用
`clicking_the_collecting_card_turns_the_flight_around` 的时钟推进方式。

2）像素级——`the_collect_handoff_is_pixel_identical`：用（1）的“最后一个可见 flight 帧”与
落地帧比较；吸附后两者应**逐像素相等**（内容矩形内外都相等）。若仍有差异，报告剩余差值与
来源，不要放宽断言。

3）`the_handoff_keeps_a_portrait_windows_aspect`：夹具必须放一个**真正竖的**窗口（例如
520×800，用现有 spbm/shm helper），不要拿 1100×700 的横窗口冒充；断言交接前后卡片里内容的
宽高与接收卡一致（±1px）。

4）`the_handoff_plate_quads_coincide`：多窗口 workspace 的飞行残影 plate 屏幕矩形与静态卡
`Plate` 矩形相差 < 0.5px。

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib the_collect_handoff`
Expected: FAIL（字段仍在/像素有跳变）。

- [ ] **Step 3: 实现**

- 重命名 `texture_size` → `slot_size` 并更新所有构造点/使用点；删除 `texture_radius` 与
  `WorkspaceFlight.texture_size`，return 卡的 `slot_size = geometry.size`。
- 删除 `WORKSPACE_CARD_TEXTURE_SCALE` 与近卡纹理切换整段；flight 卡 `slot_size =
  geometry.size`（Task 6 已如此），plate 残影 `slot_size = layout.card`。
- 更新测试里的 `texture_size`/`texture_radius` 断言：改成几何/内容矩形断言（例如返程起点
  姿态直接比 `geometry`），不要为编译删断言。
- 交接：`flight_landed` 时飞行卡消失、接收卡 alpha 1，两者窗口四边形同源同投影。
- **飞行窗口四边形（2026-12-19 追加）**：flight/return 卡的窗口四边形用**完整姿态**
  （`Rectangle::from_size(card.slot_size)`），不要再把窗口 letterbox 进姿态。姿态两端都与窗口同
  宽高比，数值上 fit≈1 但不是精确 1，亚像素 letterbox 会改变边缘采样；吸附后姿态就等于接收卡
  的 content 矩形，四边形因此逐位一致。分组 workspace 的飞行终点用与渲染器相同的
  `card_window_rect(slot, window, members)`（stack-aware），不要用 slot 版 letterbox。
- **终端吸附（2026-12-19 追加）**：`WORKSPACE_LANDING_HANDOFF` 的注释一直声称“pose is snapped
  to the target”，但代码没有 snap；实测切换前一帧与接收卡的投影矩形仍差约 2px。新增
  `WORKSPACE_LANDING_SNAP = 2.5`（逻辑 px）：`outgoing_pose` 在 loc/size 四个分量都进入阈值时
  直接返回 `(to, to_angle)`，`return_pose` 同理吸附到 `flight.to`。这不改时长/曲线，只消除最后
  ≤2.5px 的残差；吸附后现有 `flight_landed` 的“姿态 ≤1px”分支会自然触发，交接帧像素一致。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage`
Expected: PASS（含既有反向/hover/图标测试）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager src/compositor.rs src/tests/stage_manager_render.rs
git commit -m "feat(stage-manager): fly the live window quad into its card"
```

---

### Task 8: 隐私填充与 rail 刷新脉冲

**Files:**
- Modify: `src/ui/stage_manager/mod.rs`（`are_animations_ongoing_on`/`advance_animations` 的
  刷新脉冲；删除 `StageRailPlan.refresh_textures`）
- Modify: `src/ui/stage_manager/render.rs`（若构造 `StageRailPlan` 仍设置该字段）
- Test: `src/tests/stage_manager_render.rs`

**Interfaces:**
- Consumes: Task 5 的 `card.privacy`、Task 6 的 Fill/Hide 渲染与 live-commit 测试
- Produces: `fill` 的黑卡像素测试；rail 打开期间按 `texture_interval_ms` 请求重绘的脉冲

说明：Task 6 已经实现了 `Fill`/`Hide` 的绘制与 hide 占位测试，也加了“提交后一个周期内更新”的
测试；本 Task 只补 `fill` 的像素断言和真正让合成器周期性重绘的脉冲。

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn a_filled_window_draws_an_opaque_black_card_in_the_rail() {
    let mut f = setup_workspace_rail_with(|config| {
        config.window_rules.push(WindowRule {
            block_out_from: Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture)),
            ..Default::default()
        });
    });
    let output = f.clarion_output(1);
    let center = resting_source_card_center(&mut f, &output);
    let image = super::stage_render::pixels(&mut f, RenderTarget::Output);
    let px = at(&image, center);
    assert!(!is_red(&px), "the window content is blocked out: {px:?}");
    assert!(px[3] == 255 && px[0] < 40 && px[1] < 40 && px[2] < 40, "black fill: {px:?}");
}
```

再加一个脉冲的纯测试：rail 打开且静止时，`are_animations_ongoing_on` 在一段时间后返回 true
（脉冲），而 `advance_animations` 之后再次返回 false，直到下一个周期。

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p clarion --lib a_filled_window_draws`
Expected: FAIL（没有 fill 的像素覆盖；脉冲不存在）。

- [ ] **Step 3: 实现**

- 补 `fill` 像素测试所需的最小改动（Task 6 已画黑卡；若像素不符则修 Fill 路径）。
- 在 `OutputState` 里加 `refresh_at: Option<Duration>`：`plan_workspaces` 看到 rail 打开时设置；
  `are_animations_ongoing_on(output)` 在 `now >= refresh_at` 时返回 true（请求一帧）；
  `advance_animations` 把到期的 `refresh_at` 推后 `texture_interval_ms`。效果是 rail 打开期间
  每 `texture_interval_ms` 一帧，而不是每帧。
- 删除 `StageRailPlan.refresh_textures` 及其构造（live 采样不需要 per-card budget）。

- [ ] **Step 4: 跑测试**

Run: `cargo test -p clarion --lib stage_manager_render`
Expected: PASS（含 Task 6 的 live-commit 测试）。

- [ ] **Step 5: 提交**

```bash
git add src/ui/stage_manager src/tests/stage_manager_render.rs
git commit -m "feat(stage-manager): keep live rail thumbnails private and fresh"
```

---

### Task 9: 缓存命中测试、文档与全量门禁

**Files:**
- Modify: `src/ui/stage_manager/render.rs`（`#[cfg(test)]` 光栅计数）
- Modify: `AGENTS.md`（台前调度段落）
- Modify: `docs/superpowers/specs/2026-12-19-stage-live-thumbnail-design.md`（实现偏差）
- Test: 全量

**Interfaces:**
- Consumes: 前 8 个 Task（Task 6 已删除离屏卡片内容路径）
- Produces: 静止 rail 不再每帧 CPU 光栅化 part；文档与实现一致；全量门禁通过

- [ ] **Step 1: 写失败测试（缓存命中）**

给 `stack_plate_pixels`/`card_overlay_pixels` 加 `#[cfg(test)]` 的 `AtomicUsize` 计数，rail
静止时渲染三帧（中间不推进动画），断言首帧之后计数不再增长。若 Task 6 已提供等价的
generation/retention 纯测试，仍保留这个像素级断言（它验证的是“没有调用”，不是缓存表结构）。

- [ ] **Step 2: 运行确认失败/通过**

Run: `cargo test -p clarion --lib cached_card_parts`
Expected: PASS（若已由 Task 6 保证则记录为回归测试；若失败按 Step 3 修）。

- [ ] **Step 3: 文档**

- `AGENTS.md` 台前调度段落改成：卡片窗口内容来自 live toplevel 纹理；plate/占位/拖放按静止
  尺寸缓存、hover/flight 只缩放四边形；圆角在 mesh 遮罩；交接靠终端吸附 + 同一纹理，无需纹理
  切换；隐私走 ScreenCapture 语义；rail 打开时每 `texture_interval_ms` 一帧。
- spec 末尾“实现偏差”记录：没有 `StageThumbnailLookup` trait（用 `Mapped::toplevel_texture`）；
  `ToplevelTexture` 字段是 `source/view/buffer_size/transform/commit`；UV 由 `view.src` +
  `to_buffer` 生成、GLES 单独翻 V；part 纹理走 `import_memory` 缓存 + per-frame generation；
  终端 `WORKSPACE_LANDING_SNAP = 3.0px`；交接验收：内容矩形内缩 1.5px 的 ≤8/通道、中心
  24×24 patch 精确相等、内容矩形外精确相等（1.5px AA 边界环不计——两条独立浮点路径在高对比
  边缘上的亚像素 coverage 差异）；已知限制：GLES external 纹理按 2D 采样、subsurface 未覆盖
  （Phase 3）。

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
git commit -m "docs: record the live rail thumbnail implementation"
```

---

## Self-Review

- Spec §4 模型 → Task 5；§5 API → Task 1/2；§5.2 遮罩 → Task 3/4；§6 合成/缓存 → Task 6；
  §7 飞行/交接 → Task 7；§8 隐私 + §7.3 刷新 → Task 8；§10 Phase 2/清理 → Task 9；
  §9 性能 → Task 6/9 的缓存与计数；§11 测试 → 各 Task 的测试 + Task 7/8/9 的像素/隐私/
  缓存测试。
- 未覆盖：Phase 3（subsurface/mipmap）按 spec 明确留作后续，不在本计划内。
- 类型一致性：`CardPrivacy`/`ToplevelTexture<T>`/`with_corner_radius`/`CardParts` 在
  Task 1/2/3/4/6/8 使用同一命名；`StageRailCard.privacy`/`slot_size` 在 Task 5/6/7 一致；
  `front` 是唯一的 live 窗口 id。

## Pre-flight rulings（2026-12-19）

1. 纹理查询不走新 trait/`OutputScene`：`render_output` 已有 `WindowLookup<Mapped>`，纹理在
   `render_cards_*` 内按需构造（`from_surface` 需要 `&mut Renderer`，对象安全 trait 做不到）。
2. `ToplevelTexture` 需要 `commit`/`transform`（mesh damage 与 UV），`SolidColor` 纹理返回
   `None`。
3. 圆角遮罩用卡片平面尺寸 + 半径，不从 `geometry()` 的投影包围盒推导。
4. 卡片模型不新增 `window` 字段；`front` 就是 live 窗口 id，保留 `workspace`。字段删除统一
   放到 Task 7，和测试迁移同一提交，保证每个 Task 全绿。
5. plate/占位/Fill 走 `import_memory` 的缓存纹理 + mesh 四边形，不使用 `MemoryRenderBuffer`
   （它的纹理句柄拿不到）。
6. 平铺回退（无 mesh）保留 `mapped.render_normal`，不参与 live 纹理改造。
7. Vulkan `.spv` 用 `glslc` 重新生成并提交；native 测试按 `capture_screenshot.rs` 的方式跳过。
8. `texture_interval_ms` 只做“重绘脉冲”，不再重建每张卡的内容。
