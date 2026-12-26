//! Six-column D-pad and grid navigation helpers.

use crate::model::Direction;

/// Number of app tiles visible per row in both Home and Grid views.
pub const COLUMNS: usize = 6;

/// Which top-level focus zone held focus before jumping to the menu button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusSection {
    HomeApps,
    HomeWidgets,
    Grid,
}

/// Which Home section is currently active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeSection {
    Apps,
    Widgets,
}

/// Six visible tiles per Home page. Arrow keys cross page boundaries without
/// changing the selected dispatcher ID; Up/Down keep the column where possible.
#[must_use]
pub fn page_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match direction {
        Direction::Left => index.saturating_sub(1),
        Direction::Right => (index + 1).min(count - 1),
        Direction::Up => index.saturating_sub(COLUMNS),
        Direction::Down => (index + COLUMNS).min(count - 1),
    }
}

/// Scrollable 6xN grid. Left/Right wrap linearly across the catalog;
/// Up/Down move vertically between rows, clamping at the edges; Down goes to
/// the last app of a shorter row.
#[must_use]
pub fn grid_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match direction {
        Direction::Left => (index + count - 1) % count,
        Direction::Right => (index + 1) % count,
        Direction::Up => {
            if index >= COLUMNS {
                index - COLUMNS
            } else {
                index
            }
        }
        Direction::Down => grid_down_target(index, count).unwrap_or(index),
    }
}

/// Grid index below the tile at `index`, or `None` when the six-column grid
/// has no row below it. A partial last row clamps to its end.
#[must_use]
pub fn grid_down_target(index: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let index = index.min(count - 1);
    if (index / COLUMNS + 1) * COLUMNS >= count {
        return None;
    }
    Some((index + COLUMNS).min(count - 1))
}

/// A grid focus target: a Quick access slot or an All apps tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridSlot {
    Quick(usize),
    All(usize),
}

impl GridSlot {
    /// Catalogue index of the focused app.
    #[must_use]
    pub const fn app(self) -> usize {
        match self {
            Self::Quick(i) | Self::All(i) => i,
        }
    }
}

/// Result of one arrow key in the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMove {
    Slot(GridSlot),
    MenuButton,
}

/// Move across Quick access (the first six apps) and All apps.
#[must_use]
pub fn grid_slot_focus(slot: GridSlot, count: usize, direction: Direction) -> GridMove {
    if count == 0 {
        return match direction {
            Direction::Up => GridMove::MenuButton,
            _ => GridMove::Slot(slot),
        };
    }
    let quick = count.min(COLUMNS);
    match slot {
        GridSlot::Quick(k) => {
            let k = k.min(quick - 1);
            GridMove::Slot(match direction {
                Direction::Left => GridSlot::Quick(k.saturating_sub(1)),
                Direction::Right => GridSlot::Quick((k + 1).min(quick - 1)),
                Direction::Up => return GridMove::MenuButton,
                Direction::Down => GridSlot::All(k),
            })
        }
        GridSlot::All(i) => {
            let i = i.min(count - 1);
            GridMove::Slot(if direction == Direction::Up && i < COLUMNS {
                GridSlot::Quick(i.min(quick - 1))
            } else {
                GridSlot::All(grid_focus(i, count, direction))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_down_target_needs_a_row_below() {
        assert_eq!(grid_down_target(0, 0), None);
        assert_eq!(grid_down_target(1, 6), None);
        assert_eq!(grid_down_target(5, 6), None);
        assert_eq!(grid_down_target(0, 7), Some(6));
        assert_eq!(grid_down_target(5, 7), Some(6));
        assert_eq!(grid_down_target(6, 7), None);
        assert_eq!(grid_down_target(2, 12), Some(8));
        assert_eq!(grid_down_target(5, 12), Some(11));
        assert_eq!(grid_down_target(11, 12), None);
        assert_eq!(grid_down_target(4, 9), Some(8));
    }

    #[test]
    fn page_focus_clamps_across_six_column_pages() {
        assert_eq!(page_focus(0, 0, Direction::Right), 0);
        assert_eq!(page_focus(0, 8, Direction::Left), 0);
        assert_eq!(page_focus(5, 8, Direction::Right), 6);
        assert_eq!(page_focus(7, 8, Direction::Right), 7);
        assert_eq!(page_focus(7, 8, Direction::Up), 1);
        assert_eq!(page_focus(1, 8, Direction::Down), 7);
    }

    #[test]
    fn grid_focus_wraps_horizontally_and_clamps_vertically() {
        assert_eq!(grid_focus(0, 0, Direction::Left), 0);
        assert_eq!(grid_focus(0, 8, Direction::Left), 7);
        assert_eq!(grid_focus(7, 8, Direction::Right), 0);
        assert_eq!(grid_focus(2, 8, Direction::Up), 2);
        assert_eq!(grid_focus(7, 8, Direction::Up), 1);
        assert_eq!(grid_focus(3, 8, Direction::Down), 7);
        assert_eq!(grid_focus(7, 8, Direction::Down), 7);
    }

    #[test]
    fn quick_access_clamps_and_links_to_all_apps() {
        use GridMove::{MenuButton, Slot};
        use GridSlot::{All, Quick};
        let go = grid_slot_focus;
        assert_eq!(go(Quick(0), 20, Direction::Left), Slot(Quick(0)));
        assert_eq!(go(Quick(5), 20, Direction::Right), Slot(Quick(5)));
        assert_eq!(go(Quick(2), 4, Direction::Right), Slot(Quick(3)));
        assert_eq!(go(Quick(3), 4, Direction::Right), Slot(Quick(3)));
        assert_eq!(go(Quick(2), 20, Direction::Down), Slot(All(2)));
        assert_eq!(go(Quick(2), 20, Direction::Up), MenuButton);
        assert_eq!(go(All(3), 20, Direction::Up), Slot(Quick(3)));
        assert_eq!(go(All(9), 20, Direction::Up), Slot(All(3)));
        assert_eq!(go(All(0), 20, Direction::Left), Slot(All(19)));
    }

    #[test]
    fn empty_grid_only_reaches_the_menu_button() {
        let slot = GridSlot::Quick(0);
        assert_eq!(
            grid_slot_focus(slot, 0, Direction::Up),
            GridMove::MenuButton
        );
        assert_eq!(
            grid_slot_focus(slot, 0, Direction::Down),
            GridMove::Slot(slot)
        );
    }
}
