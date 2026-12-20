# 桌面图标网格自由落位（设计）

- 日期：2026-12-20
- 范围：Clarion Shell 桌面图标的位置模型、持久化、拖拽、导航
- 状态：已实现（2026-12-20）

## 1. 目标

桌面图标从“只保存顺序、自动压实”改为**网格自由落位**：

- 图标吸附到 112×112 的网格单元，但可以留空、不自动压实；
- 每个文件持久化自己的 `(column, row)`；
- 拖到空格直接落位；拖到已占用的格子时，**原图标被挤到最近的空格**；
- 新文件**追加在已定位图标的末尾之后**，不主动填补中间空隙；
- 保留现有行为：拖到文件夹图标上仍是移入文件夹；`自动整理` 回到目录优先 + 字母序的压实网格；
- 明确不做：自由像素放置、图标重叠、网格溢出时滚动、按显示器分别保存、吸附参考线。

## 2. 数据模型

`desktop-positions.json` 升级为 v2，按目录、按文件名保存格子坐标：

```json
{
  "version": 2,
  "directories": {
    "/home/you/Desktop": {
      "报告.pdf": [0, 2],
      "project/": [1, 0]
    }
  }
}
```

- 键是文件名（目录内唯一）；值是 `[column, row]`，`column` 从右往左（0 = 最右列），`row` 从上到下。
- 文件没有保存坐标时：按默认排序（目录在前、名称小写、路径）**追加在已定位图标的最大 rank 之后**，沿列优先扫描顺序取后续空格。
- 位置按目录共享，不按显示器区分；在行列更少的输出上加载时夹取进网格，冲突用同一套“最近空格”规则解决，不改写已保存位置。
- v1（纯名字数组）自动迁移：按旧显示顺序压实成格子；第一次写入时升级为 v2。
- 兼容：未知顶层字段保留；损坏文件回退默认排序；空目录条目删除。

## 3. 网格几何

- 行数**只由输出决定**：`rows = floor(可用高度 / 112)`（不再随文件数量增长——否则新增文件会让所有格子移位）。
- `cell(column,row)`：`x = width - (column+1) * cell_width`，`y = row * 112`；`cell_width = min(112, width)`；tile 为格子内缩 4px/2px、高 106px。
- 列的可用数量 `max_columns = max(1, floor(width / cell_width))`；越界坐标夹取到 `[0, max_columns-1] × [0, rows-1]`。
- 扫描顺序（rank）：`column * rows + row`，即最右列从上到下，再向左一列。
- 空格允许存在；`content_height()` 固定为可用高度，不再随文件数增长。

## 4. 放置与冲突

所有放置都是纯函数，输入是“已占用的格子集合”：

- `append(names)`：从已定位图标的最大 rank + 1 开始，按 rank 递增找空格；不回头填更小的空隙。
- `push_to_nearest_free(occupied, from)`：从 `from` 的 rank 开始按 rank 递增（跨列继续）找第一个空格；跳过已占用；找不到时向后扩展到新列（column 可超过 `max_columns` 时夹取到最后一列，见下）。
- 拖拽落位：目标格子由指针位置换算（`cell_at`，夹取）。拖入的图标（一个或多个）占据目标格及组内相对偏移；被占用的原图标逐个 `push_to_nearest_free`。
- 多选整组拖动：以主图标的目标格为锚，组内保持 `(Δcolumn, Δrow)`；整组夹取后逐个落位，冲突者挤出。
- 载入时的越界/冲突：所有已保存的坐标先夹取；若多个文件落在同一格，按名称顺序保留先者，其余 `push_to_nearest_free`。

## 5. 交互

- 内部拖拽：`drop_slot` 从 `usize` 变为 `Cell`；高亮该格子；松手调用 `place_drop(paths, target)`。
- 拖到文件夹图标：仍是移入文件夹（不参与格子冲突）。
- 框选：命中测试用每个图标的 `tile(cell)`；逻辑不变。
- 方向键：按格子几何找该方向上**最近的图标**（主轴距离优先、次轴距离次之），不再依赖列表下标。
- `新建文件夹`：占用 `append` 得到的第一个格子。
- `自动整理`：删除该目录的 v2 条目（回到压实默认排序）。

## 6. 代码结构

- 新增纯逻辑模块 `clarion-shell/src/desktop_layout.rs`：
  - `Cell { column, row }`（Copy/Eq/Hash，与 `[usize;2]` 互转）；
  - `DesktopGeometry`（`new(viewport, edges)`、`cell`、`tile`、`cell_at`、`contains`、`rows`、`max_columns`）；
  - 放置函数（`append`、`push_to_nearest_free`、`place_group`、`clamp`、`from_legacy_order`）；
  - 全部可单测，不依赖 GPUI。
- `desktop.rs`：`DesktopEntry` 不再带位置；实体持有与 `entries` 对齐的 `cells: Vec<Cell>`，在 entries/positions/网格变化时重算（缓存键 = 目录 + 名称列表 + positions 版本 + 网格参数）。
- worker 快照携带原始 `positions`（v2 map 或 v1 order），不再在扫描线程里应用顺序；应用移到 UI（那里有窗口和网格）。
- `Work::SetOrder` → `Work::SetPlacements(Vec<(String, Cell)>)`；`AutoArrange` 仍然写空。
- 渲染、命中、拖拽高亮、框选、方向键全部改为按 `Cell` 取 `tile`。

## 7. 迁移与持久化

- v2 读写仍走 worker + `clarion-xdg` 的原子写；保留未知顶层字段。
- v1 → v2：UI 用当前网格把旧顺序压实成格子（内存中），第一次移动/自动整理时写 v2。
- 移动后**持久化全部已定位图标**（含被挤出的），保证布局稳定；未定位的新文件在应用时被赋予 append 格子并一并写入。

## 8. 测试

纯单测（`desktop_layout`）：

- 行数只由视口决定；`cell`/`tile` 列优先右到左；
- append 在末尾、不填空隙；
- 冲突推到最近空格（确定性、跳过已占用）；
- 多选组拖动保持相对偏移并夹取；
- 越界夹取与重复坐标的挤出；
- v1 顺序 → 格子迁移。

Shell 级：

- 拖拽吸附且不重叠；拖到已占格把原图标挤出；
- 新文件出现在末尾；
- 框选/方向键命中正确；
- 拖到文件夹仍移入；
- 自动整理恢复压实顺序；
- v1 文件可加载并在首次写入后变成 v2。

门禁：`cargo test --locked -p clarion-shell`（基线 507 passed / 2 ignored）与
`cargo build --locked --release -p clarion-shell`。
