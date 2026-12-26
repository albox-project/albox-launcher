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
        && id.contains('.')
        && !id.starts_with('.')
        && !id.ends_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        && !id.contains("..")
}

/// Cinema-grade Albox 4K dark-surface tile fills paired with `#F4F6FA` ink.
pub const TILE_PALETTE: [&str; 10] = [
    "#2e6da4", "#b8533e", "#6f4a9e", "#a63a48", "#454e5e", "#266f6b", "#a87b28", "#3c5e8a",
    "#8f4d5d", "#3b7a5e",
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

pub use crate::navigation::grid_down_target;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_sorted_deduplicated_and_excludes_launcher() {
        let tiles = catalog_tiles(&serde_json::json!([
            {"id":"com.albox.app.z","name":"Z","icon":"/unsafe"},
            {"id":"com.albox.app.launcher","name":"Launcher"},
            {"id":"com.albox.app.a","name":"Alpha"},
            {"id":"com.albox.app.a","name":"Duplicate"},
            {"id":"org.example.demo","name":"Vendor"},
            {"id":"demo","name":"Invalid"},
            {"id":"../escape","name":"Invalid"}
        ]))
        .unwrap();
        assert_eq!(
            tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["com.albox.app.a", "com.albox.app.z", "org.example.demo"]
        );
        assert_eq!(tiles[1].icon, "Z");
        assert!(tiles.iter().all(|t| t.icon_path.is_none()));
    }
}
