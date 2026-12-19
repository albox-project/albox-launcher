#[cfg(not(any(feature = "renderer-software", feature = "renderer-femtovg")))]
compile_error!("Enable either renderer-software or renderer-femtovg");

slint::include_modules!();

pub mod dispatcher;
pub mod glow;
pub mod model;

use slint::private_unstable_api::re_exports::{Rgb8Pixel, SharedPixelBuffer};

pub fn hero_glow(tile: &model::Tile, view: &TileView) -> GlowView {
    let derived = glow::glow_for_tile(tile, Some(&view.image));
    let rgb = derived.paint(320, 130, [0x0E, 0x10, 0x14], false);
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(320, 130);
    buffer
        .make_mut_slice()
        .iter_mut()
        .zip(rgb.chunks_exact(3))
        .for_each(|(pixel, source)| {
            *pixel = Rgb8Pixel::new(source[0], source[1], source[2]);
        });
    GlowView {
        backdrop: slint::Image::from_rgb8(buffer),
        base: slint::Color::from_rgb_u8(derived.base[0], derived.base[1], derived.base[2]),
    }
}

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
    }
}
