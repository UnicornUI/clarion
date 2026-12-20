use std::collections::HashSet;

use gpui::{point, px, Bounds, Pixels, Point, Size, size};

const DESKTOP_MARGIN: f32 = 16.;
const DESKTOP_CELL_WIDTH: f32 = 112.;
const DESKTOP_CELL_HEIGHT: f32 = 112.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Cell {
    pub column: usize,
    pub row: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DesktopGeometry {
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    rows: usize,
    cell_width: f32,
}

impl DesktopGeometry {
    pub(crate) fn new(viewport: Size<Pixels>, edges: [f32; 4]) -> Self {
        let [top, bottom, left, right] = edges;
        let width = (f32::from(viewport.width) - left - right - 2. * DESKTOP_MARGIN).max(1.);
        let height = (f32::from(viewport.height) - top - bottom - 2. * DESKTOP_MARGIN).max(1.);
        Self {
            origin: point(px(left + DESKTOP_MARGIN), px(top + DESKTOP_MARGIN)),
            width,
            height,
            rows: (height / DESKTOP_CELL_HEIGHT).floor().max(1.) as usize,
            cell_width: DESKTOP_CELL_WIDTH.min(width),
        }
    }
    pub(crate) fn rows(&self) -> usize { self.rows }
    pub(crate) fn max_columns(&self) -> usize { (self.width / self.cell_width).floor().max(1.) as usize }
    pub(crate) fn cell(&self, cell: Cell) -> Bounds<Pixels> {
        let cell = clamp_cell(cell, self.rows, self.max_columns());
        Bounds::new(point(px((self.width - (cell.column + 1) as f32 * self.cell_width).max(0.)), px(cell.row as f32 * DESKTOP_CELL_HEIGHT)), size(px(self.cell_width), px(DESKTOP_CELL_HEIGHT)))
    }
    pub(crate) fn tile(&self, cell: Cell) -> Bounds<Pixels> {
        let cell = self.cell(cell);
        Bounds::new(cell.origin + point(px(4.), px(2.)), size((cell.size.width - px(8.)).max(px(1.)), px(106.)))
    }
    pub(crate) fn cell_at(&self, local: Point<Pixels>) -> Cell {
        let x = f32::from(local.x).clamp(0., self.width.max(1.) - 0.5);
        let y = f32::from(local.y).clamp(0., self.height.max(1.) - 0.5);
        clamp_cell(Cell { column: ((self.width - x) / self.cell_width.max(1.)).floor() as usize, row: (y / DESKTOP_CELL_HEIGHT).floor() as usize }, self.rows, self.max_columns())
    }
    pub(crate) fn contains(&self, local: Point<Pixels>) -> bool {
        Bounds::new(point(px(0.), px(0.)), size(px(self.width), px(self.height))).contains(&local)
    }
    pub(crate) fn content_height(&self) -> f32 { self.height }
    pub(crate) fn origin(&self) -> Point<Pixels> { self.origin }
}

pub(crate) fn rank(cell: Cell, rows: usize) -> usize { cell.column * rows + cell.row }
pub(crate) fn cell_of_rank(value: usize, rows: usize) -> Cell { Cell { column: value / rows.max(1), row: value % rows.max(1) } }
pub(crate) fn clamp_cell(cell: Cell, rows: usize, max_columns: usize) -> Cell {
    Cell { column: cell.column.min(max_columns.saturating_sub(1)), row: cell.row.min(rows.saturating_sub(1)) }
}

fn next_free(occupied: &HashSet<Cell>, start: usize, rows: usize, max_columns: usize) -> Option<Cell> {
    let limit = rows.saturating_mul(max_columns);
    (start..limit).map(|n| cell_of_rank(n, rows)).find(|c| !occupied.contains(c))
}

pub(crate) fn append_cells(occupied: &HashSet<Cell>, names: &[String], rows: usize, max_columns: usize) -> Vec<(String, Cell)> {
    let mut result = Vec::new();
    let start = occupied.iter().map(|c| rank(*c, rows)).max().map_or(0, |n| n + 1);
    let mut used = occupied.clone();
    for (offset, name) in names.iter().enumerate() {
        let cell = next_free(&used, start + offset, rows, max_columns)
            .or_else(|| next_free(&used, 0, rows, max_columns))
            .unwrap_or_else(|| clamp_cell(cell_of_rank(start + offset, rows), rows, max_columns));
        used.insert(cell);
        result.push((name.clone(), cell));
    }
    result
}

pub(crate) fn push_to_nearest_free(occupied: &HashSet<Cell>, from: Cell, rows: usize, max_columns: usize) -> Option<Cell> {
    next_free(occupied, rank(clamp_cell(from, rows, max_columns), rows), rows, max_columns)
}

pub(crate) fn place_group(current: &[(String, Cell)], moving: &[String], target: Cell, rows: usize, max_columns: usize) -> Vec<(String, Cell)> {
    if moving.is_empty() { return current.to_vec(); }
    let by_name: std::collections::HashMap<_, _> = current.iter().map(|(n, c)| (n, *c)).collect();
    let anchor = by_name.get(&moving[0]).copied().unwrap_or(target);
    let moving_set: HashSet<_> = moving.iter().collect();
    let mut result: Vec<(String, Cell)> = current.iter().filter(|(n, _)| !moving_set.contains(n)).cloned().collect();
    let mut used: HashSet<Cell> = result.iter().map(|(_, c)| *c).collect();
    for name in moving {
        let old = by_name.get(name).copied().unwrap_or(anchor);
        let desired = clamp_cell(Cell { column: target.column.saturating_add(old.column).saturating_sub(anchor.column), row: target.row.saturating_add(old.row).saturating_sub(anchor.row) }, rows, max_columns);
        let cell = if !used.contains(&desired) { desired } else { push_to_nearest_free(&used, desired, rows, max_columns).unwrap_or(desired) };
        used.insert(cell);
        result.push((name.clone(), cell));
    }
    result
}

pub(crate) fn from_legacy_order(names: &[String], rows: usize, max_columns: usize) -> Vec<(String, Cell)> {
    names.iter().enumerate().map(|(n, name)| (name.clone(), clamp_cell(cell_of_rank(n, rows), rows, max_columns))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn n(s: &[&str]) -> Vec<String> { s.iter().map(|s| (*s).into()).collect() }
    #[test] fn geometry_is_viewport_based() { let g = DesktopGeometry::new(size(px(900.), px(900.)), [0.;4]); assert_eq!(g.rows(), 7); assert_eq!(g.max_columns(), 7); assert_eq!(g.content_height(), 868.); }
    #[test] fn cell_and_tile_are_right_to_left() { let g = DesktopGeometry::new(size(px(300.), px(300.)), [0.;4]); assert_eq!(f32::from(g.cell(Cell {column:0,row:0}).origin.x), 156.); assert_eq!(f32::from(g.tile(Cell {column:0,row:0}).origin.x), 160.); }
    #[test] fn append_does_not_fill_gaps() { let used = [Cell {column:0,row:0}, Cell {column:0,row:2}].into_iter().collect(); assert_eq!(append_cells(&used, &n(&["x"]), 4, 2)[0].1, Cell {column:0,row:3}); }
    #[test] fn push_skips_occupied() { let used = [Cell {column:0,row:0},Cell {column:0,row:1}].into_iter().collect(); assert_eq!(push_to_nearest_free(&used, Cell {column:0,row:0}, 3, 1), Some(Cell {column:0,row:2})); }
    #[test] fn group_preserves_offsets() { let current = vec![("a".into(),Cell{column:0,row:0}),("b".into(),Cell{column:1,row:1})]; let got=place_group(&current,&n(&["a","b"]),Cell{column:1,row:1},3,3); assert_eq!(got[0].1,Cell{column:1,row:1}); assert_eq!(got[1].1,Cell{column:2,row:2}); }
    #[test] fn legacy_is_compacted() { assert_eq!(from_legacy_order(&n(&["a","b"]),2,2)[1].1,Cell{column:0,row:1}); }
}
