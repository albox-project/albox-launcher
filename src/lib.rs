#[cfg(not(any(
    feature = "renderer-software",
    feature = "renderer-femtovg",
    feature = "renderer-skia-opengl"
)))]
compile_error!("Enable renderer-skia-opengl, renderer-femtovg or renderer-software");

slint::include_modules!();

pub mod controller;
pub mod debug;
pub mod dispatcher;
pub mod model;
pub mod navigation;
pub mod quick_access;

pub fn tile_view(tile: &model::Tile) -> TileView {
    let digits = tile.color.trim_start_matches('#');
    let color = u32::from_str_radix(digits.get(..6).unwrap_or("315c9b"), 16)
        .map(|rgb| slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
        .unwrap_or(slint::Color::from_rgb_u8(49, 92, 155));
    let (image, has_icon_image) = match tile
        .icon_path
        .as_ref()
        .and_then(|path| slint::Image::load_from_path(path).ok())
    {
        Some(image) => (image, true),
        None => (slint::Image::default(), false),
    };
    TileView {
        label: tile.label.clone().into(),
        icon: tile.icon.clone().into(),
        color,
        image,
        has_icon_image,
        running: false,
        favorite: false,
    }
}

fn   zz_probe( ) {   }
