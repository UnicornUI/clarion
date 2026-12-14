# Phase 7 — spawnserver（niri 同步）— 已完成

上游参考：niri `main`（2026-12-13 评估）。这是**独立分支**特性，可以整分支弃用；
不影响 Phase 1–6 的行为。

## 结果

已在本分支完成移植（`e7b16514` + `6a6a6a79` + `fdc29c3c` 一次落地）。
与上游的唯一实现差异：spawnserver 子进程**延迟到第一条命令才创建**，避免测试里每次构造合成器都
启动子进程；其余协议与错误处理同上游。逐项证据见
`.superpowers/sdd/2026-12-14-niri-sync-phase7/progress.md`。

## 目标

把 Clarion 的「双击 fork + setsid」启动路径换成 niri 的 spawnserver：

- 父进程不再 double-fork，改为把 `(command, token, env, cwd)` 通过 `async_channel` 发给
  一个独立的 spawnserver 进程；spawnserver 负责 `setsid`、`systemd-run --scope`、
  `XDG_ACTIVATION_TOKEN`、`RUST_BACKTRACE` 过滤与 `xdg-dbus-proxy` 环境。
- 启动失败不再静默；父进程退出时 spawnserver 也跟着退出（管道 EOF）。

上游三提交：

| 提交 | 内容 |
| --- | --- |
| `e7b16514` | 实现 spawnserver；用 `async-process` 取代 double-fork；`Spawner` 挂到 `State` |
| `6a6a6a79` | 校验 message 的 args/env 数量，拒绝畸形报文 |
| `fdc29c3c` | scope 名去掉 `app-` 前缀 |

## Clarion 现状

- `src/utils/spawning.rs`：485 行，结构接近上游改动前的版本；
  `spawn` / `spawn_sh` 是自由函数，double-fork + `CHILD_ENV`/`CHILD_DISPLAY` 全局。
- `src/main.rs`：`spawn` / `spawn_sh` 用于 CLI 命令与 `spawn-at-startup`；
  `notify_fd()` 在设置完 state 后写 `READY=1`。
- `src/input/mod.rs`：`Action::Spawn` / `Action::SpawnSh` 两个调用点。
- `src/compositor.rs:9397`、`src/utils/xwayland/satellite.rs`：`spawn` 与 `CHILD_DISPLAY`。
- `src/cli.rs`：`command: Vec<OsString>`。

## 落地顺序（建议新分支）

1. `Cargo.toml`：加 `async-process`，把 `async-io` 从可选改为必需（`dbus` feature 不再
   `dep:async-io`）。`Cargo.lock` 只增加 `async-process` 及其直接依赖。
2. 整文件移植上游 `src/utils/spawning.rs`（`Spawner`、`run_spawnserver`、`set_cloexec`、
   `Message` 的 args/env 数量校验、scope 名不带 `app-`），把 `niri` 字样换成 `clarion`、
   `NIRI_SOCKET` 换成 Clarion 的 socket 变量名。
3. `src/cli.rs`：`command: Vec<String>`（spawnserver 走 JSON，不再需要 `OsString`）。
4. `src/main.rs`：最早处处理 `clarion-spawnserver` 参数 → `run_spawnserver()`；
   `notify_fd` 提前取 fd 并设 CLOEXEC；`State` 创建后 `state.spawner` 用于 CLI/自启动命令。
5. `src/compositor.rs`：`Clarion` 持有 `Spawner`（`spawning::Spawner::new()`），
   替换 `spawn(command, None)` 与 `CHILD_DISPLAY` 的写入路径。
6. `src/input/mod.rs`：`Action::Spawn`/`SpawnSh` 改调 `self.clarion.spawner.spawn*`。
7. `src/utils/xwayland/satellite.rs`：`spawn` 调用改走 spawner（Xwayland 启动仍可保留
   `CHILD_DISPLAY` 全局，spawnserver 读环境即可）。

## 验收

- 单测（`spawning.rs` 内已有测试基线）：参数/环境数量校验拒绝畸形报文、`scope_name`
  不含 `app-` 前缀、EOF 时 spawnserver 退出。
- 全量门禁：`cargo test --workspace`、`cargo test -p clarion-shell`、`cargo build --locked`。
- live 冒烟：`spawn "foot"`、`spawn-sh "echo hi >> /tmp/x"`、
  `spawn-at-startup`（systemd user service 下进入 transient scope）、
  bubblewrap/Steam/Flatpak 的 `xdg-dbus-proxy` 路径、退出合成器后子进程不残留。
- 回滚：整分支弃用，不影响 `upstream/smithay-2bfaac35` 主干。
