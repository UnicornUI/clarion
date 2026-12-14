# Phase 6 — 隐私、锁屏与截屏（niri 同步）

上游参考：niri `main`（本轮评估 2026-12-13）。基线 pin 与 Smithay vendor 见
`docs/wiki/Development:-Upstream-Sync.md`；总分类见 `docs/niri-upstream-sync-2026-12-13.md` §5 Phase 6。

## 目标

把 niri 的隐私/锁屏/截屏相关行为对齐到 Clarion：

| 任务 | 上游 | 内容 |
| --- | --- | --- |
| 6.4 | `f3c3c161` | ScreenCast 接口版本 5，同时发 `PipeWireStreamAdded` 与 `PipeWireStreamAddedV2`（带 `node-serial`） |
| 6.2 | `886f4294` | 锁屏时显示输入法的 layer surface |
| 6.3 | `2da4b28a` | 锁屏表面上的 popup |
| 6.5 | `99e8152d` + `3c9833af` | `drm-lease` 输出配置 + 断开时撤销租约 |
| 6.1 | `689c1e91` | `block-out-from kind="hide"`（比 `screencast` 更强：连客户端截图/mru 也隐藏） |

## 约束

- 每个任务先补测试再实现；配置类改动必须同步 KDL 解析测试与
  `crates/clarion-config/tests/schema.rs` 的 `ADDED_*` 白名单。
- 6.1 触及窗口快照/关闭动画/缩略图与场景，需要确认 Clarion 的 `block_out_from` 现有语义再改。
- 6.5 的 `drm-lease` 依赖 `src/backend/tty.rs` 的连接器所有权，先读现有 lease 实现。
- 每个任务完成即跑 `cargo test -p clarion --lib` + 相关 crate 测试；每个 Phase 收尾跑全量
  `cargo test --workspace`、`cargo test -p clarion-shell`、`cargo build --locked`。

## 顺序

6.4（独立）→ 6.2 → 6.3（二者共享锁屏场景）→ 6.5 → 6.1（最大）。
