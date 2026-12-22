use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TileKind {
    App,
    Settings,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TileAction {
    #[default]
    Dispatcher,
    Builtin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub color: String,
    pub kind: TileKind,
    pub action: TileAction,
    // Render fixtures may supply images; dispatcher catalog never supplies paths.
    pub icon_path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct CatalogApp {
    id: String,
    name: String,
    icon: Option<String>,
}

pub fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with("com.albox.app.")
        && id.len() > "com.albox.app.".len()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        && !id.contains("..")
}

pub const TILE_PALETTE: [&str; 7] = [
    "#7fbbe8", "#e88f7f", "#c07dd6", "#e96464", "#969696", "#9fe87f", "#e1e87f",
];

/// Only dispatcher-supplied entries become installed-app tiles. Never resolve icon paths.
pub fn catalog_tiles(apps: &serde_json::Value) -> Result<Vec<Tile>, String> {
    let apps = apps.as_array().ok_or("invalid dispatcher catalog")?;
    let mut sorted = std::collections::BTreeMap::new();
    for entry in apps {
        let Ok(app) = serde_json::from_value::<CatalogApp>(entry.clone()) else {
            continue;
        };
        if !valid_id(&app.id) || app.id == "com.albox.app.launcher" || app.name.trim().is_empty() {
            continue;
        }
        let fallback = app.name.chars().next().unwrap_or('?').to_string();
        let icon = app
            .icon
            .filter(|icon| icon.chars().count() <= 4 && !icon.chars().any(char::is_control))
            .unwrap_or(fallback);
        sorted.entry(app.id.clone()).or_insert(Tile {
            id: app.id,
            label: app.name,
            icon,
            color: TILE_PALETTE[0].into(),
            kind: TileKind::App,
            action: TileAction::Dispatcher,
            icon_path: None,
        });
    }
    Ok(sorted
        .into_values()
        .enumerate()
        .map(|(i, mut tile)| {
            tile.color = TILE_PALETTE[i % TILE_PALETTE.len()].into();
            tile
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub fn move_focus(index: usize, count: usize, columns: usize, direction: Direction) -> usize {
    if count == 0 || columns == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    let row = index / columns;
    let col = index % columns;
    match direction {
        Direction::Left if col > 0 => index - 1,
        Direction::Right if col + 1 < columns && index + 1 < count => index + 1,
        Direction::Up if row > 0 => (index - columns).min(count - 1),
        Direction::Down if index + columns < count => index + columns,
        _ => index,
    }
}

/// Grid index below the home apps row tile at `index`, or `None` when the
/// five-column grid has no row below it. A partial last row clamps to its end.
pub fn home_down_target(index: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let index = index.min(count - 1);
    if (index / 5 + 1) * 5 >= count {
        return None;
    }
    Some((index + 5).min(count - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_down_target_needs_a_row_below() {
        assert_eq!(home_down_target(1, 5), None);
        assert_eq!(home_down_target(1, 3), None);
        assert_eq!(home_down_target(1, 6), Some(5));
        assert_eq!(home_down_target(1, 7), Some(6));
        assert_eq!(home_down_target(7, 12), Some(11));
        assert_eq!(home_down_target(11, 12), None);
        assert_eq!(home_down_target(0, 0), None);
    }
    #[test]
    fn catalog_is_sorted_deduplicated_and_excludes_launcher() {
        let tiles = catalog_tiles(&serde_json::json!([
            {"id":"com.albox.app.z","name":"Z","icon":"/unsafe"},
            {"id":"com.albox.app.launcher","name":"Launcher"},
            {"id":"com.albox.app.a","name":"Alpha"},
            {"id":"com.albox.app.a","name":"Duplicate"},
            {"id":"../escape","name":"Invalid"}
        ]))
        .unwrap();
        assert_eq!(
            tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["com.albox.app.a", "com.albox.app.z"]
        );
        assert_eq!(tiles[1].icon, "Z");
        assert!(tiles.iter().all(|t| t.icon_path.is_none()));
    }
}
