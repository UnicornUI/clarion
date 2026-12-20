// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop icon grid geometry and placement rules.
//!
//! Icons sit on a fixed grid that fills down from the right edge. The grid is
//! allowed to keep holes, so a saved layout is a per-file cell rather than a
//! list index. Everything here is pure: the desktop view owns the pixels and
//! the worker owns persistence.
use std::collections::{HashMap, HashSet};

use gpui::{point, px, size, Bounds, Pixels, Point, Size};

/// Breathing room between the output's reserved edges and the first cell.
const DESKTOP_MARGIN: f32 = 16.;
const DESKTOP_CELL_WIDTH: f32 = 112.;
const DESKTOP_CELL_HEIGHT: f32 = 112.;

/// A grid slot. `column` counts from the right edge (0 is the rightmost
/// column) and `row` counts down from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Cell {
    pub column: usize,
    pub row: usize,
}

/// Output-local grid geometry in logical pixels. The row count only depends on
/// the viewport, never on the number of icons, so adding a file cannot move an
/// already placed icon.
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

    pub(crate) fn rows(&self) -> usize {
        self.rows
    }

    pub(crate) fn max_columns(&self) -> usize {
        (self.width / self.cell_width).floor().max(1.) as usize
    }

    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    pub(crate) fn content_height(&self) -> f32 {
        self.height
    }

    pub(crate) fn origin(&self) -> Point<Pixels> {
        self.origin
    }

    pub(crate) fn local_position(
        &self,
        position: Point<Pixels>,
        offset: Point<Pixels>,
    ) -> Point<Pixels> {
        position - self.origin - offset
    }

    pub(crate) fn cell(&self, cell: Cell) -> Bounds<Pixels> {
        let cell = clamp_cell(cell, self.rows, self.max_columns());
        Bounds::new(
            point(
                px((self.width - (cell.column + 1) as f32 * self.cell_width).max(0.)),
                px(cell.row as f32 * DESKTOP_CELL_HEIGHT),
            ),
            size(px(self.cell_width), px(DESKTOP_CELL_HEIGHT)),
        )
    }

    /// The painted tile inside a cell: horizontally inset by 4px so neighbouring
    /// labels never touch, and 106px tall so the label sits above the next row.
    pub(crate) fn tile(&self, cell: Cell) -> Bounds<Pixels> {
        let cell = self.cell(cell);
        Bounds::new(
            cell.origin + point(px(4.), px(2.)),
            size(
                (cell.size.width - px(8.)).max(px(1.)),
                px(106.),
            ),
        )
    }

    pub(crate) fn cell_at(&self, local: Point<Pixels>) -> Cell {
        let x = f32::from(local.x).clamp(0., self.width.max(1.) - 0.5);
        let y = f32::from(local.y).clamp(0., self.height.max(1.) - 0.5);
        clamp_cell(
            Cell {
                column: ((self.width - x) / self.cell_width.max(1.)).floor() as usize,
                row: (y / DESKTOP_CELL_HEIGHT).floor() as usize,
            },
            self.rows,
            self.max_columns(),
        )
    }

    pub(crate) fn contains(&self, local: Point<Pixels>) -> bool {
        Bounds::new(point(px(0.), px(0.)), size(px(self.width), px(self.height))).contains(&local)
    }
}

/// Scan order: the rightmost column top to bottom, then the next column left.
pub(crate) fn rank(cell: Cell, rows: usize) -> usize {
    cell.column * rows + cell.row
}

pub(crate) fn cell_of_rank(value: usize, rows: usize) -> Cell {
    let rows = rows.max(1);
    Cell {
        column: value / rows,
        row: value % rows,
    }
}

pub(crate) fn clamp_cell(cell: Cell, rows: usize, max_columns: usize) -> Cell {
    Cell {
        column: cell.column.min(max_columns.saturating_sub(1)),
        row: cell.row.min(rows.saturating_sub(1)),
    }
}

fn next_free(
    occupied: &HashSet<Cell>,
    start: usize,
    rows: usize,
    max_columns: usize,
) -> Option<Cell> {
    let limit = rows.saturating_mul(max_columns);
    (start..limit)
        .map(|n| cell_of_rank(n, rows))
        .find(|cell| !occupied.contains(cell))
}

/// Assign cells to `names` after the last positioned icon. Earlier holes are
/// only used when the space after the last icon is exhausted.
pub(crate) fn append_cells(
    occupied: &HashSet<Cell>,
    names: &[String],
    rows: usize,
    max_columns: usize,
) -> Vec<(String, Cell)> {
    let mut result = Vec::new();
    let start = occupied
        .iter()
        .map(|cell| rank(*cell, rows))
        .max()
        .map_or(0, |rank| rank + 1);
    let mut used = occupied.clone();
    let mut cursor = start;
    for name in names {
        let cell = next_free(&used, cursor, rows, max_columns)
            .or_else(|| next_free(&used, 0, rows, max_columns))
            .unwrap_or_else(|| clamp_cell(cell_of_rank(cursor, rows), rows, max_columns));
        cursor = rank(cell, rows) + 1;
        used.insert(cell);
        result.push((name.clone(), cell));
    }
    result
}

/// The first free cell at or after `from` in scan order.
pub(crate) fn push_to_nearest_free(
    occupied: &HashSet<Cell>,
    from: Cell,
    rows: usize,
    max_columns: usize,
) -> Option<Cell> {
    next_free(
        occupied,
        rank(clamp_cell(from, rows, max_columns), rows),
        rows,
        max_columns,
    )
}

/// Move `moving` so its first name lands on `target`, keeping the group's
/// relative offsets. Icons already occupying a destination cell are pushed to
/// the nearest free cell (the design's "expel the occupant" rule).
pub(crate) fn place_group(
    current: &[(String, Cell)],
    moving: &[String],
    target: Cell,
    rows: usize,
    max_columns: usize,
) -> Vec<(String, Cell)> {
    if moving.is_empty() {
        return current.to_vec();
    }
    let mut by_name: HashMap<String, Cell> = current.iter().cloned().collect();
    let anchor = by_name.get(&moving[0]).copied().unwrap_or(target);
    let moving_set: HashSet<&String> = moving.iter().collect();
    // Cells held by icons that stay put. The moving icons are placed one by
    // one, so a vacated cell is free for an expelled occupant.
    let mut used: HashSet<Cell> = current
        .iter()
        .filter(|(name, _)| !moving_set.contains(name))
        .map(|(_, cell)| *cell)
        .collect();
    for name in moving {
        let old = by_name.get(name).copied().unwrap_or(anchor);
        let desired = clamp_cell(
            Cell {
                column: target
                    .column
                    .saturating_add(old.column)
                    .saturating_sub(anchor.column),
                row: target.row.saturating_add(old.row).saturating_sub(anchor.row),
            },
            rows,
            max_columns,
        );
        let occupant = by_name
            .iter()
            .find(|(other, cell)| **cell == desired && !moving_set.contains(other))
            .map(|(other, _)| (*other).clone());
        if let Some(occupant) = occupant {
            // A full grid keeps the overlap; that is the documented limit.
            if let Some(free) = push_to_nearest_free(&used, desired, rows, max_columns) {
                by_name.insert(occupant, free);
                used.insert(free);
            }
        }
        by_name.insert(name.clone(), desired);
        used.insert(desired);
    }
    current
        .iter()
        .map(|(name, _)| (name.clone(), by_name[name]))
        .collect()
}

/// Index of the icon immediately in the direction of `(dc, dr)` (grid axes:
/// `+1` column moves left on screen). Primary-axis distance is compared first
/// and cross-axis distance second, so a diagonal icon is chosen when nothing
/// sits in the same line.
pub(crate) fn nearest_in_direction(
    cells: &[Cell],
    current: Cell,
    dc: i64,
    dr: i64,
) -> Option<usize> {
    cells
        .iter()
        .enumerate()
        .filter_map(|(index, cell)| {
            let dcolumn = cell.column as i64 - current.column as i64;
            let drow = cell.row as i64 - current.row as i64;
            let (primary, cross) = if dc != 0 {
                (dcolumn * dc, drow.abs())
            } else {
                (drow * dr, dcolumn.abs())
            };
            (primary > 0).then_some((index, primary, cross))
        })
        .min_by_key(|&(index, primary, cross)| (primary, cross, index))
        .map(|(index, _, _)| index)
}

/// Compact a v1 order (a plain name list) into cells, right to left.
pub(crate) fn from_legacy_order(
    names: &[String],
    rows: usize,
    max_columns: usize,
) -> Vec<(String, Cell)> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                name.clone(),
                clamp_cell(cell_of_rank(index, rows), rows, max_columns),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).into()).collect()
    }

    #[test]
    fn geometry_is_viewport_based() {
        let grid = DesktopGeometry::new(size(px(900.), px(900.)), [0.; 4]);
        assert_eq!(grid.rows(), 7);
        assert_eq!(grid.max_columns(), 7);
        assert_eq!(grid.content_height(), 868.);
    }

    #[test]
    fn cell_and_tile_are_right_to_left() {
        let grid = DesktopGeometry::new(size(px(300.), px(300.)), [0.; 4]);
        let cell = Cell { column: 0, row: 0 };
        assert_eq!(f32::from(grid.cell(cell).origin.x), 156.);
        assert_eq!(f32::from(grid.tile(cell).origin.x), 160.);
    }

    #[test]
    fn append_does_not_fill_gaps() {
        let used = [Cell { column: 0, row: 0 }, Cell { column: 0, row: 2 }]
            .into_iter()
            .collect();
        assert_eq!(
            append_cells(&used, &names(&["x"]), 4, 2)[0].1,
            Cell { column: 0, row: 3 }
        );
    }

    #[test]
    fn push_skips_occupied() {
        let used = [
            Cell { column: 0, row: 0 },
            Cell { column: 0, row: 1 },
        ]
        .into_iter()
        .collect();
        assert_eq!(
            push_to_nearest_free(&used, Cell { column: 0, row: 0 }, 3, 1),
            Some(Cell { column: 0, row: 2 })
        );
    }

    #[test]
    fn nearest_follows_the_grid_axes() {
        let cells = from_legacy_order(&names(&[
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n",
        ]), 4, 4)
        .into_iter()
        .map(|(_, cell)| cell)
        .collect::<Vec<_>>();
        assert_eq!(nearest_in_direction(&cells, cells[0], 0, 1), Some(1));
        assert_eq!(nearest_in_direction(&cells, cells[3], 0, 1), None);
        assert_eq!(nearest_in_direction(&cells, cells[0], 0, -1), None);
        assert_eq!(nearest_in_direction(&cells, cells[1], 1, 0), Some(5));
        assert_eq!(nearest_in_direction(&cells, cells[5], -1, 0), Some(1));
        assert_eq!(nearest_in_direction(&cells, cells[13], 1, 0), None);
        assert_eq!(nearest_in_direction(&cells, cells[13], -1, 0), Some(9));
        assert_eq!(nearest_in_direction(&cells, cells[0], 0, 0), None);
    }

    #[test]
    fn group_pushes_occupants_to_free_cells() {
        let current = vec![
            ("a".into(), Cell { column: 0, row: 0 }),
            ("b".into(), Cell { column: 0, row: 1 }),
        ];
        let placed = place_group(&current, &names(&["b"]), Cell { column: 0, row: 0 }, 4, 2);
        assert_eq!(placed[1].1, Cell { column: 0, row: 0 });
        assert_eq!(placed[0].1, Cell { column: 0, row: 1 });
    }

    #[test]
    fn group_preserves_offsets() {
        let current = vec![
            ("a".into(), Cell { column: 0, row: 0 }),
            ("b".into(), Cell { column: 1, row: 1 }),
        ];
        let placed = place_group(&current, &names(&["a", "b"]), Cell { column: 1, row: 1 }, 3, 3);
        assert_eq!(placed[0].1, Cell { column: 1, row: 1 });
        assert_eq!(placed[1].1, Cell { column: 2, row: 2 });
    }

    #[test]
    fn legacy_is_compacted() {
        assert_eq!(
            from_legacy_order(&names(&["a", "b"]), 2, 2)[1].1,
            Cell { column: 0, row: 1 }
        );
    }
}
