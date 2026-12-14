# Smithay 跟随 niri 升级到 `2bfaac35` 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 vendored Smithay 从 `65aa86fa` 跟随 niri 升到 `2bfaac35`，并落地三个依赖新 API 的 niri 行为（xdg-deco v2、服务端按键重复、SolidColor 直接 scanout），使 `cargo test --workspace` 与 vendor 记录审计全绿。

**Architecture:** 用上游 `2bfaac35` 的完整仓库树替换 `third_party/smithay`，保留并重打 `clarion-smithay.patch`；`Cargo.toml` 的两个 Smithay crate 都改为指向 vendor 树；然后在 Clarion 侧做三处 API/行为适配。

**Tech Stack:** Rust 2021（Clarion）/ 2024（Smithay）、Smithay `0.7.0`、Cargo `[patch]`、`scripts/test_vendor_records.py`。

**Spec:** `docs/niri-upstream-sync-2026-12-13.md`（§0 移植原则、§5 Phase 1）

## Global Constraints

- 不运行 `cargo fmt`（仓库有自己的 `rustfmt.toml`）。
- 不引入新的 clippy 警告（基线：bin 5 条）。
- `Cargo.lock` 里 `libc` 必须保持 `0.2.189`；不要 `cargo update` 全量。
- 未获明确指示前不 commit / push；每个任务的 Commit 步骤默认只暂存并说明，等确认后提交。
- `third_party/smithay` 必须同时满足：`python3 -m pytest -q scripts/test_vendor_records.py`、
  `AGENTS.md` 提到新 rev 的前 9 位、`README.realand.txt` 的 `Revision:` 与新树一致。
- 本阶段只改 Smithay pin 与直接依赖它的三处行为；不夹带 Phase 2+ 的功能移植。

## Review Focus

- **HDR/颜色与 KMS 同帧提交**：本地补丁的核心断言不能在新 upstream 的 atomic commit 流程里被静默放宽。
- **seat 交接（libseat pause/activate）**：补丁改了 `session/libseat.rs` 与 `libseat/pause.rs`，新 upstream 的 grab mutex 拆分可能改变暂停顺序。
- **layer-shell 反向锚点**：新 upstream 修了 opposite-anchor；Shell 的 bar/Dock 必须仍在正确边缘、全屏下位置不跳。
- **按键重复**：`repeat_rate = 0`、a11y 拦截的按键、锁屏/切 VT 时进行中的重复，三者都不能产生残影重复。
- **`smithay-drm-extras` 来源**：它现在与 `smithay` 取自不同 rev；改完后两者必须来自同一棵树。

---

### Task 1: 取回上游树并校验

**Files:**
- Create: `/tmp/opencode/smithay-2bfaac35/`
- Verify: `third_party/smithay/clarion-smithay.patch`、`third_party/smithay/README.realand.txt`（只读）

**Interfaces:**
- Produces: `/tmp/opencode/smithay-2bfaac35/`（上游 `2bfaac35` 的干净树）、`/tmp/opencode/smithay-2bfaac35.orig/`（用于生成补丁的对照副本）。

- [ ] **Step 1: 下载并解包**

```sh
cd /tmp/opencode
rm -rf smithay-2bfaac35 smithay-2bfaac35.orig smithay-2bfaac35.tar.gz
curl -fL --retry 3 -o smithay-2bfaac35.tar.gz \
  https://codeload.github.com/Smithay/smithay/tar.gz/2bfaac35071c939d093102ccb4edec072c55fe5b
mkdir -p smithay-2bfaac35
tar xzf smithay-2bfaac35.tar.gz -C smithay-2bfaac35 --strip-components=1
cp -a smithay-2bfaac35 smithay-2bfaac35.orig
```

- [ ] **Step 2: 校验仓库形状与版本**

```sh
test -f /tmp/opencode/smithay-2bfaac35/Cargo.toml
test -d /tmp/opencode/smithay-2bfaac35/smithay-drm-extras
grep -E '^(name|version|rust-version) ' /tmp/opencode/smithay-2bfaac35/Cargo.toml
grep -n 'set_compositor_side_repeat' /tmp/opencode/smithay-2bfaac35/src/input/keyboard/mod.rs
ls /tmp/opencode/smithay-2bfaac35/src/input/keyboard/
```

Expected: `name = "smithay"`、`version = "0.7.0"`、`rust-version = "1.88"`；
`set_compositor_side_repeat` 命中；`src/input/keyboard/repeat.rs` 存在。

- [ ] **Step 3: 确认本地补丁的 8 个目标文件仍然存在**

```sh
grep '^+++ b/' third_party/smithay/clarion-smithay.patch | sed 's|^+++ b/||' | while read -r f; do
  test -f "/tmp/opencode/smithay-2bfaac35/$f" || echo "MISSING: $f"
done
```

Expected: 没有 `MISSING` 输出。

---

### Task 2: 替换 vendor 树并保留记录文件

**Files:**
- Modify: `third_party/smithay/`（整树替换）
- Preserve: `third_party/smithay/README.realand.txt`、`third_party/smithay/clarion-smithay.patch`

**Interfaces:**
- Consumes: `/tmp/opencode/smithay-2bfaac35/`
- Produces: `third_party/smithay/` = 上游树 + 两个记录文件（补丁尚未应用）。

- [ ] **Step 1: 备份两个记录文件**

```sh
cp third_party/smithay/README.realand.txt /tmp/opencode/README.realand.txt
cp third_party/smithay/clarion-smithay.patch /tmp/opencode/clarion-smithay.patch
sha256sum /tmp/opencode/README.realand.txt /tmp/opencode/clarion-smithay.patch
```

- [ ] **Step 2: 整树替换**

```sh
rm -rf third_party/smithay
cp -a /tmp/opencode/smithay-2bfaac35 third_party/smithay
cp /tmp/opencode/README.realand.txt third_party/smithay/README.realand.txt
cp /tmp/opencode/clarion-smithay.patch third_party/smithay/clarion-smithay.patch
test -f third_party/smithay/src/lib.rs && echo tree-ok
```

- [ ] **Step 3: 试打补丁，记录冲突**

```sh
cd third_party/smithay
patch -p1 --dry-run < clarion-smithay.patch; echo "dry-run-exit=$?"
```

Expected: 要么 `exit=0`，要么打印 hunk 失败清单。把失败清单记录到本任务注释，进入 Task 3。

---

### Task 3: 重打本地补丁

**Files:**
- Modify: `third_party/smithay/`（只改 8 个文件）
- Modify: `third_party/smithay/clarion-smithay.patch`

**Interfaces:**
- Consumes: Task 2 的 vendor 树与 `clarion-smithay.patch`
- Produces: 应用了本地补丁的 vendor 树；`clarion-smithay.patch` 可在 `2bfaac35` 干净树上重放。

- [ ] **Step 1: 应用能自动合入的部分**

```sh
cd third_party/smithay
patch -p1 --forward < clarion-smithay.patch; echo "apply-exit=$?"
find . -name '*.rej' -o -name '*.orig' | sort
```

- [ ] **Step 2: 手工移植被拒的 hunk**

按 upstream 新代码逐个重写。补丁语义（不可丢弃）：

| 文件 | 语义 |
| --- | --- |
| `src/backend/allocator/swapchain.rs` | 空闲暂存池按字节预算回收 |
| `src/backend/drm/compositor/mod.rs` | HDR/颜色属性与帧在同一 KMS commit 提交 |
| `src/backend/drm/surface/atomic.rs` | 延迟渲染重试 |
| `src/backend/drm/surface/mod.rs` | buffer age 重置但不释放已持有的 slot |
| `src/backend/renderer/mod.rs` | 渲染 trait 的延迟重试挂钩 |
| `src/backend/renderer/utils/wayland.rs` | 对应的渲染路径 |
| `src/backend/session/libseat.rs` | seat 交接时的暂停/销毁顺序 |
| `src/backend/session/libseat/pause.rs` | 同上 |

- [ ] **Step 3: 清掉补丁残留文件**

```sh
cd third_party/smithay
find . \( -name '*.rej' -o -name '*.orig' \) -delete
test -z "$(find . -name '*.rej')" && echo no-rejects
```

---

### Task 4: 重新生成并验证补丁

**Files:**
- Modify: `third_party/smithay/clarion-smithay.patch`
- Verify: `/tmp/opencode/smithay-2bfaac35.orig/` 与 `third_party/smithay/`

**Interfaces:**
- Consumes: Task 3 的 vendor 树
- Produces: 可复现的 `clarion-smithay.patch`（`git apply`/`patch -p1` 均可）

- [ ] **Step 1: 用干净树对照生成补丁**

```sh
cd /tmp/opencode
rm -rf a b && cp -a smithay-2bfaac35.orig a && cp -a /home/unicorn/codelib/RustCode/clarion/third_party/smithay b
rm -f b/README.realand.txt b/clarion-smithay.patch
diff -ruN a b > clarion-smithay.patch.raw || true
grep -c '^diff \|^--- a/' clarion-smithay.patch.raw
```

Note: `a/` 与 `b/` 目录名让 `---`/`+++` 头自带 `a/`、`b/` 前缀，`patch -p1` 与
`git apply` 都能直接吃。若 `diff` 输出包含 `clarion-smithay.patch` 自身或记录文件，
把它们从 raw 里剔除。

- [ ] **Step 2: 验证补丁能重放且结果一致**

```sh
cd /tmp/opencode
rm -rf verify && cp -a smithay-2bfaac35.orig verify
(cd verify && patch -p1 --quiet < /tmp/opencode/clarion-smithay.patch.raw)
diff -ruN verify b | head -20
```

Expected: `diff` 无输出（除记录文件）。有输出就回到 Task 3。

- [ ] **Step 3: 落盘补丁**

```sh
cp /tmp/opencode/clarion-smithay.patch.raw \
   /home/unicorn/codelib/RustCode/clarion/third_party/smithay/clarion-smithay.patch
grep -c '^--- a/' \
   /home/unicorn/codelib/RustCode/clarion/third_party/smithay/clarion-smithay.patch
```

Expected: 8（与 `AGENTS.md` 记录的 8 文件一致；若手工移植合并了 hunk 导致文件数变化，
同步修改 `AGENTS.md` 与 `README.realand.txt` 的「eight files」描述）。

---

### Task 5: 更新 Cargo pin、lock 与记录

**Files:**
- Modify: `Cargo.toml:37-47,238-240`
- Modify: `Cargo.lock`
- Modify: `third_party/smithay/README.realand.txt`
- Modify: `AGENTS.md`（third_party 段）

**Interfaces:**
- Consumes: Task 4 的 vendor 树
- Produces: `cargo metadata` 中 `smithay` 与 `smithay-drm-extras` 都解析到 `third_party/smithay`。

- [ ] **Step 1: 改两个 rev 并补上 `smithay-drm-extras` 的 patch**

`Cargo.toml` 的 workspace 依赖：

```toml
[workspace.dependencies.smithay]
git = "https://github.com/Smithay/smithay.git"
rev = "2bfaac35071c939d093102ccb4edec072c55fe5b"
default-features = false

[workspace.dependencies.smithay-drm-extras]
git = "https://github.com/Smithay/smithay.git"
rev = "2bfaac35071c939d093102ccb4edec072c55fe5b"
```

`[patch]` 段：

```toml
[patch."https://github.com/Smithay/smithay.git"]
smithay = { path = "third_party/smithay" }
smithay-drm-extras = { path = "third_party/smithay/smithay-drm-extras" }
```

- [ ] **Step 2: 刷新 lock 并确认两者都来自 path**

```sh
cargo metadata --format-version 1 --locked > /dev/null; echo "locked-exit=$?"
cargo update -p smithay -p smithay-drm-extras
cargo metadata --format-version 1 | python3 -c '
import json,sys
m=json.load(sys.stdin)
for p in m["packages"]:
    if p["name"] in ("smithay","smithay-drm-extras"):
        print(p["name"], p["version"], p["source"])
'
```

Expected: 两个包的 `source` 为 `null`（path 依赖），版本 `0.7.0` / `0.1.0`。

- [ ] **Step 3: 更新记录文件**

`third_party/smithay/README.realand.txt`：

```markdown
Revision: `2bfaac35071c939d093102ccb4edec072c55fe5b` (2026-12-09)
Version: 0.7.0
```

`AGENTS.md` 的 third_party 段把「vendor 树的上游基线是 git `65aa86fa…`」改为
`2bfaac35…`，并把 `rev = "2923f224…"` 的描述改为「刚推进到 `2bfaac35`」。

- [ ] **Step 4: 跑 vendor 记录审计**

```sh
python3 -m pytest -q scripts/test_vendor_records.py
```

Expected: PASS（4 个测试类全部通过）。

---

### Task 6: 适配 xdg-deco v2

**Files:**
- Modify: `src/handlers/xdg_shell.rs`（`impl XdgDecorationHandler`）
- Modify: `src/utils/mod.rs`（`update_tiled_state` 注释）

**Interfaces:**
- Consumes: Smithay `2bfaac35` 的 `XdgDecorationHandler`
- Produces: 与 niri `5f503eec` 等价的行为；无 API 变化。

- [ ] **Step 1: 先跑现有装饰/平铺测试建立基线**

```sh
cargo test -p clarion --lib tiled_state 2>&1 | tail -5
cargo test -p clarion --lib decoration 2>&1 | tail -5
```

Expected: 记录当前通过/失败集合，后续必须一致。

- [ ] **Step 2: 补 `decoration_destroyed`**

在 `src/handlers/xdg_shell.rs` 的 `impl XdgDecorationHandler for State` 末尾加入：

```rust
    fn decoration_destroyed(&mut self, _toplevel: ToplevelSurface) {
        // We rely on Smithay's decoration_mode (which it resets on its own), and don't track any
        // state on our own. Nothing to do here.
    }
```

- [ ] **Step 3: 修正过期注释**

`src/utils/mod.rs::update_tiled_state` 里把「we always set it upon binding the global and never
reset to None」改成「we always set it upon binding the global」。

- [ ] **Step 4: 复跑 Step 1 的两个测试**

```sh
cargo test -p clarion --lib tiled_state 2>&1 | tail -5
cargo test -p clarion --lib decoration 2>&1 | tail -5
```

Expected: 与 Step 1 一致，无新增失败。

---

### Task 7: 服务端按键重复

**Files:**
- Modify: `src/compositor.rs`（`Clarion` 字段、seat 初始化、`stop_key_repeat`）
- Modify: `src/input/mod.rs`（`input_intercept` 闭包、`start_key_repeat` 改名、重载路径）
- Test: `src/input/mod.rs` 内联 `mod tests`

**Interfaces:**
- Consumes: `smithay::input::keyboard::repeat::KeyRepeat`、`Keyboard::set_compositor_side_repeat`、
  `Keyboard::input_repeat`
- Produces: `Clarion::key_repeat: KeyRepeat<State>`；`Clarion::start_bind_repeat`（原 `start_key_repeat`
  改名，调用点全部更新）。

- [ ] **Step 1: 读新 API 签名**

```sh
grep -n 'pub fn ' third_party/smithay/src/input/keyboard/repeat.rs
grep -n 'fn set_compositor_side_repeat\|fn input_repeat' -A4 third_party/smithay/src/input/keyboard/mod.rs
```

Expected: `KeyRepeat::key_event(..., time: InputTime, ...)` 与
`Keyboard::input_repeat(..., time: u32, ...)`。若实际签名不同，按签名调整调用；
Clarion 的 `on_keyboard` 已有 `let time = Event::time(&event);`（`InputTime`）。

- [ ] **Step 2: 写失败测试（纯逻辑守卫）**

在 `src/input/mod.rs` 的测试模块加：

```rust
#[test]
fn key_repeat_starts_for_forwarded_and_ends_for_a11y_consumed_release() {
    assert!(should_feed_key_repeat(false, true));
    assert!(should_feed_key_repeat(false, false));
    assert!(should_feed_key_repeat(true, false));
    assert!(!should_feed_key_repeat(true, true));
}
```

- [ ] **Step 3: 跑测试确认失败**

```sh
cargo test -p clarion --lib key_repeat_starts_for_forwarded -- --nocapture
```

Expected: FAIL（`should_feed_key_repeat` 未定义）。

- [ ] **Step 4: 实现守卫并接上 key repeat**

`src/input/mod.rs` 顶部的 keyboard 导入补上 `FilterResult`：

```rust
use smithay::input::keyboard::{keysyms, FilterResult, KeyboardSource, Keysym, Layout, ModifiersState};
```

再在 `src/input/mod.rs` 加：

```rust
/// Whether a key event should be fed to compositor-side key repeat.
///
/// Accessibility-consumed presses never reach `suppressed_keys`, so they must be skipped;
/// their releases must still reach the helper so an ongoing repeat can be cancelled.
fn should_feed_key_repeat(consumed_by_a11y: bool, pressed: bool) -> bool {
    !consumed_by_a11y || !pressed
}
```

在 `input_intercept` 闭包最前面（`let key_code = event.key_code();` 之前）加：

```rust
                if should_feed_key_repeat(*consumed_by_a11y, pressed) {
                    this.clarion.key_repeat.key_event(
                        &keyboard,
                        event.key_code(),
                        event.state(),
                        time,
                        |state, key_code, time| {
                            if state.clarion.suppressed_keys.contains(&key_code) {
                                return;
                            }
                            let keyboard = state.clarion.seat.get_keyboard().unwrap();
                            let serial = SERIAL_COUNTER.next_serial();
                            keyboard.input_repeat(
                                state,
                                key_code,
                                serial,
                                time,
                                |_state, _mods, _keysym| FilterResult::<()>::Forward,
                            );
                        },
                    );
                }
```

在 `src/compositor.rs`：

```rust
use smithay::input::keyboard::repeat::KeyRepeat;
```

```rust
    pub key_repeat: KeyRepeat<State>,
```

在 `seat.add_keyboard(...)` 之后：

```rust
    keyboard.set_compositor_side_repeat(true);
    let key_repeat = KeyRepeat::new(event_loop.clone());
```

在构造 `Clarion { .. }` 的字段列表加 `key_repeat,`。

- [ ] **Step 5: 重命名并停止重复**

`src/input/mod.rs`：`start_key_repeat` → `start_bind_repeat`（含调用点）。
`src/compositor.rs` 里已有的停止路径（`stop_key_repeat` 或等价函数）追加：

```rust
        self.key_repeat.stop();
```

配置重载处（`repeat_rate` 变化分支）追加同样一行。

- [ ] **Step 6: 跑测试**

```sh
cargo test -p clarion --lib key_repeat_starts_for_forwarded
cargo test -p clarion --lib bind_repeat
```

Expected: 新测试 PASS；原有 bind repeat 测试全 PASS。

---

### Task 8: SolidColor 直接 scanout 与 layer 锚点验证

**Files:**
- Modify: `src/render_helpers/solid_color.rs`
- Verify: `src/compositor.rs`（layer 位置）、Shell bar/Dock 行为

**Interfaces:**
- Consumes: Smithay `UnderlyingStorage::SolidColor`（`2bfaac35`）
- Produces: 纯色表面可参与直接 scanout；layer 反向锚点行为与 niri 一致。

- [ ] **Step 1: 确认新 API 存在**

```sh
grep -rn "SolidColor" third_party/smithay/src/backend/renderer/element/mod.rs third_party/smithay/src/backend/renderer/mod.rs | head
grep -n "fn underlying_storage" -A8 src/render_helpers/solid_color.rs
```

- [ ] **Step 2: 返回 UnderlyingStorage::SolidColor**

```rust
    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        Some(UnderlyingStorage::SolidColor(self.color))
    }
```

（按 `UnderlyingStorage` 在 `2bfaac35` 的实际变体签名调整；若它借用 renderer，则按签名传参。）

- [ ] **Step 3: 编译并跑渲染相关测试**

```sh
cargo check -p clarion
cargo test -p clarion --lib scanout
cargo test -p clarion --lib background_effect
```

Expected: 编译通过；无 scanout/背景测试回归。

- [ ] **Step 4: layer 锚点人工核对**

```sh
cargo build --locked --release -p clarion-shell
```

在嵌套后端里检查：顶栏贴顶、Dock 贴底、全屏窗口下 layer 不跳、右/下锚点弹窗不镜像。
（Clarion 的 Smithay 补丁不涉及锚点，这一步确认 upstream 修复生效且无本地回归。）

---

### Task 9: 全量门禁与验收

**Files:**
- Verify: 整个 workspace

- [ ] **Step 1: 编译与测试**

```sh
python3 -m pytest -q scripts/test_vendor_records.py
cargo check --workspace --locked
cargo test --workspace
cargo test --locked -p clarion-shell
cargo build --locked
```

Expected: 全部通过；已知 flake
`view::dock_folder_tests::dragging_a_file_over_an_open_folder_magnifies_the_app_under_it`
并行跑整套时可能失败，单跑必须通过。

- [ ] **Step 2: vendor 补丁自测**

```sh
cd third_party/smithay
cargo test --lib --no-default-features rectangle_subtract_rects_many_checks_all_rects
```

Expected: PASS。

- [ ] **Step 3: live 冒烟**

```sh
clarion --version
clarion msg version
wayland-info | grep -E 'ext_image_copy_capture|image_capture_source_manager'
clarion msg casts
wl-mirror -b extcopy-dmabuf <output>
```

人工确认：HDR 开关、输出缩放/旋转、VT 切换与锁屏、直接 scanout、剪贴板/主选区、
按键重复（含 `repeat_rate 0`）、bar/Dock 位置。

- [ ] **Step 4: 更新 ledger**

在 `docs/wiki/Development:-Upstream-Sync.md`：

- Current pins：Smithay `2bfaac35`、本次记录日期与分支 HEAD。
- What has already been ported：新增「服务端按键重复、xdg-deco v2、SolidColor scanout」。
- Ledger 表加一行：`2026-12-13 | niri 87b89442 | 2bfaac35 | <HEAD> | Phase 1 …`。

---

## 回滚

- 本阶段落在独立分支 `upstream/smithay-2bfaac35`，完成后已合并回 `feat/gpui-standalone`。
- 回滚 = 恢复 `Cargo.toml` 的两个 rev 与 `[patch]`、`git checkout` vendor 树与 `Cargo.lock`。
- 若只有某一处适配出问题（例如按键重复），可以保留 vendor 升级、单独回退该提交。
