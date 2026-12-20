# 桌面图标网格自由落位 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use `- [ ]`.

**Goal:** 桌面图标从“只保存顺序、自动压实”改为按文件保存网格坐标的**网格自由落位**：允许空格、拖拽吸附、被占用时把原图标挤到最近空格、新文件追加在末尾；保留文件夹移入、自动整理、框选、多选拖动、方向键导航。

**Architecture:** 新增纯逻辑 `clarion-shell/src/desktop_layout.rs`（`Cell`、`DesktopGeometry`、append/push/place/migrate），不依赖 GPUI；`desktop.rs` 持有与 `entries` 对齐的 `cells`，渲染/命中/拖拽全部按 `Cell` 取 tile；worker 只负责 v2 持久化与 v1 读取。

**Spec:** `docs/superpowers/specs/2026-12-20-desktop-free-grid-placement-design.md`

## Global Constraints

- 不运行 `cargo fmt`。
- TDD：每个 Task 先写失败测试，再实现。
- 每个 Task 后跑 `cargo test --locked -p clarion-shell`（基线 507 passed / 2 ignored）。
- 收尾跑 `cargo build --locked --release -p clarion-shell`；安装走 `scripts/install-shell.py`，只在用户明确要求时执行。
- 不改 Dock 文件夹、Wallpaper、compositor。
- 透明度/主题/渲染风格不变；本次只改位置模型与交互。

---

### Task 1: 纯布局模块

**Files:**
- Create: `clarion-shell/src/desktop_layout.rs`
- Modify: `clarion-shell/src/main.rs`（`mod desktop_layout;`）
- Test: 同文件 `#[cfg(test)]`

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Cell { pub column: usize, pub row: usize }

#[derive(Clone, Copy, Debug)]
pub(crate) struct DesktopGeometry {
    // 与现有 DesktopGrid 相同的 origin/width/height/rows/cell_width
}
impl DesktopGeometry {
    pub(crate) fn new(viewport: Size<Pixels>, edges: [f32; 4]) -> Self;
    pub(crate) fn rows(&self) -> usize;
    pub(crate) fn max_columns(&self) -> usize;
    pub(crate) fn cell(&self, cell: Cell) -> Bounds<Pixels>;
    pub(crate) fn tile(&self, cell: Cell) -> Bounds<Pixels>;
    pub(crate) fn cell_at(&self, local: Point<Pixels>) -> Cell;
    pub(crate) fn contains(&self, local: Point<Pixels>) -> bool;
    pub(crate) fn content_height(&self) -> f32;
}

pub(crate) fn rank(cell: Cell, rows: usize) -> usize;       // column * rows + row
pub(crate) fn cell_of_rank(rank: usize, rows: usize) -> Cell;
pub(crate) fn clamp_cell(cell: Cell, rows: usize, max_columns: usize) -> Cell;
pub(crate) fn append_cells(
    occupied: &HashSet<Cell>, names: &[String], rows: usize, max_columns: usize,
) -> Vec<(String, Cell)>;
pub(crate) fn push_to_nearest_free(
    occupied: &HashSet<Cell>, from: Cell, rows: usize, max_columns: usize,
) -> Option<Cell>;
pub(crate) fn place_group(
    current: &[(String, Cell)], moving: &[String], target: Cell,
    rows: usize, max_columns: usize,
) -> Vec<(String, Cell)>;   // 返回移动后的全部放置
pub(crate) fn from_legacy_order(
    names: &[String], rows: usize, max_columns: usize,
) -> Vec<(String, Cell)>;
```

规则：
- `rows = floor(可用高度 / 112).max(1)`，与文件数无关；`cell_width = 112.min(width)`；`max_columns = (width / cell_width).floor().max(1)`。
- `cell` 列优先右到左：`x = width - (column+1)*cell_width`，`y = row*112`；`tile` 内缩 4/2、高 106。
- `append_cells`：从已占用的最大 rank + 1 开始按 rank 递增找空格；**不回头填小空隙**；超出网格时夹取到最后一列（满格溢出为已知限制）。
- `push_to_nearest_free`：从 `from` 的 rank 开始递增找空格（跳过已占用），找不到返回 `None`。
- `place_group`：`moving` 以第一个为锚，锚落到 `target`；组内保持 `(Δcolumn,Δrow)`；整组夹取；被占用的原图标逐个 `push_to_nearest_free`。
- `from_legacy_order`：按列表顺序压实成 rank 0..n 的格子。

- [ ] **Step 1: 写失败测试**（行数只由视口决定、tile/cell 对称、append 末尾不填空、push 跳过占用、组拖动保持偏移并夹取、v1 迁移、满格行为）
- [ ] **Step 2: 运行确认失败**（模块不存在）
- [ ] **Step 3: 实现**
- [ ] **Step 4: 跑测试通过**
- [ ] **Step 5: 提交** `feat(shell): add the desktop free-grid layout model`

---

### Task 2: v2 持久化与 v1 迁移

**Files:**
- Modify: `clarion-shell/src/desktop.rs`（`load_desktop_order`/`save_desktop_order` 替换为 placements）
- Test: `desktop.rs` 的 `#[cfg(test)]`

**Interfaces:**
```rust
#[derive(Default, Debug, Clone)]
struct DesktopPositions {
    placements: HashMap<String, Cell>,   // v2
    legacy_order: Vec<String>,           // v1，需要网格才能转格子
}
fn load_desktop_positions(environment, directory) -> DesktopPositions;
fn save_desktop_positions(environment, directory, cells: &[(String, Cell)]) -> Result<()>;
```
- `version: 2`；`directories[dir]` 是 `{ name: [column, row] }`。
- 读到 v1 数组 → `legacy_order`；读到 v2 对象 → `placements`。
- 保存空列表删除该目录条目；保留其它顶层字段；原子写、0600。
- 读取损坏 JSON → 空，不 panic。

- [ ] **Step 1: 失败测试**（v1 解析、v2 解析、round-trip、保留未知键、空删除）
- [ ] **Step 2: 确认失败**
- [ ] **Step 3: 实现**
- [ ] **Step 4: 通过 + `cargo test --locked -p clarion-shell`**
- [ ] **Step 5: 提交** `feat(shell): persist desktop icon cells in desktop-positions.json v2`

---

### Task 3: UI 位置快照与渲染/命中

**Files:**
- Modify: `clarion-shell/src/desktop.rs`
- Test: `desktop.rs` 测试

**Interfaces:**
- worker `Update::Snapshot` 携带 `positions: DesktopPositions`；扫描线程不再调用 `apply_desktop_order`。
- 实体新增 `cells: Vec<Cell>`（与 `entries` 对齐）与缓存键（目录、名称列表、positions 指纹、`DesktopGeometry` 参数）；在 `ensure_cells(window)` 里计算：
  1. 起始 placements = v2 坐标（夹取）；冲突按名称顺序保留先者、其余 `push_to_nearest_free`；v1 用 `from_legacy_order`；
  2. 未定位文件按默认排序 `append_cells`；
  3. 全部写入 `cells`。
- 渲染/命中/框选/拖拽/新建文件夹全部改为 `geometry.tile(self.cells[i])`；`drop_slot: Option<Cell>`，高亮 `geometry.cell(cell)`。
- 方向键：在 `cells` 上按几何找该方向最近的图标（主轴距离优先、次轴次之）。

- [ ] **Step 1: 失败测试**（新文件在末尾、v1 迁移后渲染顺序、框选/命中按格子、方向键最近）
- [ ] **Step 2: 确认失败**
- [ ] **Step 3: 实现**
- [ ] **Step 4: 通过 + shell 全量**
- [ ] **Step 5: 提交** `feat(shell): place desktop icons by cell`

---

### Task 4: 拖拽落位、挤出、多选与自动整理

**Files:**
- Modify: `clarion-shell/src/desktop.rs`（`drag_drop_plan`、`reorder_drop` → `place_drop`、`auto_arrange`、worker `Work`）
- Test: `desktop.rs`

**Interfaces:**
- `Work::SetOrder(Vec<String>)` → `Work::SetPlacements(Vec<(String, Cell)>)`；`AutoArrange` 仍写空。
- `drag_drop_plan` 返回 `(Option<PathBuf>, Option<Cell>)`（文件夹优先；内部拖拽才返回格子）。
- `place_drop(paths, target)`：
  - 拖拽集合 = 选中集合（若被拖路径在选中内）否则单个；用 `place_group` 计算新放置；
  - 被挤出的图标一起更新；
  - `self.cells` 同步更新，`entries` 顺序不变；
  - `enqueue(Work::SetPlacements(all cells))`。
- 拖到文件夹图标：维持 `MoveInto`。
- `auto_arrange`：清空 placements（下次渲染由 `append_cells` 压实）。

- [ ] **Step 1: 失败测试**（拖到空格吸附；拖到已占格挤出原图标；多选整组偏移；自动整理清空）
- [ ] **Step 2: 确认失败**
- [ ] **Step 3: 实现**
- [ ] **Step 4: 通过 + shell 全量**
- [ ] **Step 5: 提交** `feat(shell): snap desktop drags to free cells and push occupants aside`

---

### Task 5: 文档与门禁

**Files:**
- Modify: `AGENTS.md`（桌面段落：位置模型、v2 文件、挤出规则、新文件末尾、自动整理）
- Test: 全量

- [ ] **Step 1:** `cargo test --locked -p clarion-shell` 全绿（记录 passed/ignored）
- [ ] **Step 2:** `cargo build --locked --release -p clarion-shell` 通过
- [ ] **Step 3:** 更新 AGENTS 桌面段落；引用 spec 路径
- [ ] **Step 4:** 提交 `docs: record the desktop free-grid placement`

---

## Self-Review

- 设计 §2 模型 → Task 2/3；§3 几何 → Task 1；§4 放置 → Task 1/4；§5 交互 → Task 3/4；
  §6 结构 → Task 1/3；§7 迁移 → Task 2/3；§8 测试 → 各 Task。
- 明确不做：像素自由放置、重叠、溢出滚动、按显示器保存；满格溢出沿用夹取（已知限制）。
