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

/// Where focus lands after the first app list, the Home key and the side menu's Home item,
/// and when the focused app vanishes: Quick access slot 0, else the first populated widget,
/// else the menu button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultFocus {
    FirstApp,
    Widget,
    MenuButton,
}

#[must_use]
pub const fn default_focus(apps: usize, widget: bool) -> DefaultFocus {
    if apps > 0 {
        DefaultFocus::FirstApp
    } else if widget {
        DefaultFocus::Widget
    } else {
        DefaultFocus::MenuButton
    }
}

/// The Home row holds the first six apps; Left/Right stop at its ends.
#[must_use]
pub fn home_row_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    match direction {
        Direction::Left => index.saturating_sub(1),
        Direction::Right => (index + 1).min(count.min(COLUMNS) - 1),
        Direction::Up | Direction::Down => index,
    }
}

/// Scrollable 6xN grid. Left/Right stop at the row edges;
/// Up/Down move vertically between rows, clamping at the edges; Down goes to
/// the last app of a shorter row.
#[must_use]
pub fn grid_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match direction {
        Direction::Left => match index % COLUMNS {
            0 => index,
            _ => index - 1,
        },
        Direction::Right => {
            if index % COLUMNS == COLUMNS - 1 || index + 1 == count {
                index
            } else {
                index + 1
            }
        }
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
    /// Catalogue index of the focused app; `quick` is the Quick access order.
    #[must_use]
    pub fn app(self, quick: &[usize]) -> usize {
        match self {
            Self::Quick(k) => quick.get(k).copied().unwrap_or(0),
            Self::All(i) => i,
        }
    }
}

/// Quick access: favourites first, then the other apps, each in catalogue order, at most six.
#[must_use]
pub fn quick_order(favorite: &[bool]) -> Vec<usize> {
    let (fav, other): (Vec<usize>, Vec<usize>) = (0..favorite.len()).partition(|&i| favorite[i]);
    fav.into_iter().chain(other).take(COLUMNS).collect()
}

/// Result of one arrow key in the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMove {
    Slot(GridSlot),
    MenuButton,
}

/// Move across Quick access (`quick` slots) and All apps (`count` apps).
#[must_use]
pub fn grid_slot_focus(
    slot: GridSlot,
    quick: usize,
    count: usize,
    direction: Direction,
) -> GridMove {
    if count == 0 {
        return match direction {
            Direction::Up => GridMove::MenuButton,
            _ => GridMove::Slot(slot),
        };
    }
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
    fn home_row_focus_stops_at_the_six_apps() {
        assert_eq!(home_row_focus(5, 20, Direction::Right), 5);
        assert_eq!(home_row_focus(0, 20, Direction::Left), 0);
        assert_eq!(home_row_focus(2, 4, Direction::Right), 3);
        assert_eq!(home_row_focus(3, 4, Direction::Right), 3);
        assert_eq!(home_row_focus(0, 0, Direction::Right), 0);
        assert_eq!(home_row_focus(4, 20, Direction::Up), 4);
    }

    #[test]
    fn quick_order_puts_favourites_first() {
        assert_eq!(quick_order(&[]), Vec::<usize>::new());
        assert_eq!(quick_order(&[false; 8]), [0, 1, 2, 3, 4, 5]);
        let mut favorite = [false; 8];
        (favorite[3], favorite[7]) = (true, true);
        assert_eq!(quick_order(&favorite), [3, 7, 0, 1, 2, 4]);
        assert_eq!(quick_order(&[true; 4]), [0, 1, 2, 3]);
        assert_eq!(GridSlot::Quick(1).app(&[3, 7, 0]), 7);
        assert_eq!(GridSlot::All(5).app(&[]), 5);
    }

    #[test]
    fn default_focus_order() {
        assert_eq!(default_focus(1, true), DefaultFocus::FirstApp);
        assert_eq!(default_focus(0, true), DefaultFocus::Widget);
        assert_eq!(default_focus(0, false), DefaultFocus::MenuButton);
    }

    #[test]
    fn grid_focus_stops_at_row_edges_and_clamps_vertically() {
        assert_eq!(grid_focus(0, 0, Direction::Left), 0);
        assert_eq!(grid_focus(0, 8, Direction::Left), 0);
        assert_eq!(grid_focus(7, 8, Direction::Right), 7);
        assert_eq!(grid_focus(5, 20, Direction::Right), 5);
        assert_eq!(grid_focus(6, 20, Direction::Left), 6);
        assert_eq!(grid_focus(7, 20, Direction::Right), 8);
        assert_eq!(grid_focus(16, 17, Direction::Right), 16);
        assert_eq!(grid_focus(2, 8, Direction::Up), 2);
        assert_eq!(grid_focus(7, 8, Direction::Up), 1);
        assert_eq!(grid_focus(3, 8, Direction::Down), 7);
        assert_eq!(grid_focus(7, 8, Direction::Down), 7);
    }

    #[test]
    fn quick_access_clamps_and_links_to_all_apps() {
        use GridMove::{MenuButton, Slot};
        use GridSlot::{All, Quick};
        let go = |slot, count: usize, dir| grid_slot_focus(slot, count.min(COLUMNS), count, dir);
        assert_eq!(go(Quick(0), 20, Direction::Left), Slot(Quick(0)));
        assert_eq!(go(Quick(5), 20, Direction::Right), Slot(Quick(5)));
        assert_eq!(go(Quick(2), 4, Direction::Right), Slot(Quick(3)));
        assert_eq!(go(Quick(3), 4, Direction::Right), Slot(Quick(3)));
        assert_eq!(go(Quick(2), 20, Direction::Down), Slot(All(2)));
        assert_eq!(go(Quick(2), 20, Direction::Up), MenuButton);
        assert_eq!(go(All(3), 20, Direction::Up), Slot(Quick(3)));
        assert_eq!(go(All(9), 20, Direction::Up), Slot(All(3)));
        assert_eq!(go(All(0), 20, Direction::Left), Slot(All(0)));
    }

    #[test]
    fn empty_grid_only_reaches_the_menu_button() {
        let slot = GridSlot::Quick(0);
        assert_eq!(
            grid_slot_focus(slot, 0, 0, Direction::Up),
            GridMove::MenuButton
        );
        assert_eq!(
            grid_slot_focus(slot, 0, 0, Direction::Down),
            GridMove::Slot(slot)
        );
    }
}
