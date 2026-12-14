# Phase 6 — 隐私、锁屏与截屏（niri 同步）

上游参考：niri `main`（本轮评估 2026-12-13）。基线 pin 与 Smithay vendor 见
`docs/wiki/Development:-Upstream-Sync.md`；总分类见 `docs/niri-upstream-sync-2026-12-13.md` §5 Phase 6。

## 目标

把 niri 的隐私/锁屏/截屏相关行为对齐到 Clarion：

| 任务 | 上游 | 状态 |
| --- | --- | --- |
| 6.4 | `f3c3c161` | 已完成：ScreenCast 接口版本 5，V1+V2 双发（`node-serial` 回退 0） |
| 6.2 | `886f4294` | 已完成：锁屏显示输入法 layer surface（渲染 + 命中），只保留 IME 客户端 |
| 6.3 | `2da4b28a` | 已完成：锁屏表面 popup 的约束/渲染/命中/反馈 |
| 6.5 | `99e8152d` + `3c9833af` | 已完成：`drm-lease` 输出配置、运行中角色切换、断开撤销租约 |
| 6.1 | `689c1e91` | 已完成：`BlockOutFrom { target, kind }`，`kind=hide` 在截图/cast 中完全不渲染 |

## 6.1 的落地记录

`BlockOutFrom` 现在是 `DecodeScalar` 枚举（`Screencast`/`ScreenCapture`），niri 把它拆成
`{ target: BlockOutTarget, kind: BlockOutKind::{Fill,Hide} }` 结构；`kind=hide` 时窗口/图层在
**所有** target（含 Output 之外的截图、mru、关闭动画、stage/expo 预览、cast）中都不出现。
落地顺序：

1. `crates/clarion-config/src/appearance.rs` 改成结构体 + `BlockOutTarget`/`BlockOutKind`；
   `layer_rule.rs`、`window_rule.rs` 的 `#[knuffel(child, unwrap(argument))]` 去掉 `unwrap`。
2. 机械更新 ~30 个构造点（`src/**/tests`、`render_helpers/snapshot.rs`、`hardware_tests.rs`、
   `src/scene/*`、`src/tests/*`）。
3. `render_helpers/mod.rs::should_block_out` 改为先看 `kind==Hide`（任何 target 都返回 true），
   再看 target 匹配；`snapshot.rs`/`closing_window.rs`/`layer/mapped.rs`/`window_snapshot.rs`
   的隐藏路径跟随。
4. 配置解析测试（`block-out-from "screencast" kind="hide"`）、schema `BlockOutFrom` TypeSpec、
   parse 快照；`tests/fixtures/custom-fields-v1.txt` 若受影响一并更新。
5. 验收：`image_copy_capture.rs`（hide 不出现在 cast 与截图）、`mode_transitions.rs`（锁屏/预览）、
   `background_effect`、`expo_render`、`stage_render`。

## 约束

- 每个任务先补测试再实现；配置类改动必须同步 KDL 解析测试与
  `crates/clarion-config/tests/schema.rs` 的 `ADDED_*` 白名单。
- 6.1 触及窗口快照/关闭动画/缩略图与场景，需要确认 Clarion 的 `block_out_from` 现有语义再改。
- 6.5 的 `drm-lease` 依赖 `src/backend/tty.rs` 的连接器所有权，先读现有 lease 实现。
- 每个任务完成即跑 `cargo test -p clarion --lib` + 相关 crate 测试；每个 Phase 收尾跑全量
  `cargo test --workspace`、`cargo test -p clarion-shell`、`cargo build --locked`。

## 顺序

6.4（独立）→ 6.2 → 6.3（二者共享锁屏场景）→ 6.5 → 6.1（最大）。
