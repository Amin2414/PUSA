//! Metal plate texture for the Metallic Dark theme.
//!
//! The texture is the plate supplied on the Desktop (`metallic.avif`), converted
//! losslessly to PNG and embedded in the executable. Its light steel tones are
//! tone-mapped into a dark gunmetal range at load time so it keeps all of the
//! scratches and grime while body text stays readable. Nothing is written to
//! disk, so portable builds still consist of a single executable.

use eframe::egui::{Color32, ColorImage};

/// Tone curve: lift the blacks just above the panel colour and compress the
/// bright plate into a dark-steel range. The source is roughly 0..250 with a
/// mean around 140, so the curve lands near 6..92 with a mean around 48.
const BLACK_LIFT: f32 = 6.0;
const GAMMA: f32 = 1.25;
const HIGHLIGHT_RANGE: f32 = 92.0;

fn tone(value: u8) -> f32 {
    BLACK_LIFT + (value as f32 / 255.0).powf(GAMMA) * HIGHLIGHT_RANGE
}

fn dither(x: usize, y: usize) -> f32 {
    // Deterministic +/-0.5 LSB noise to break up banding in the smooth areas.
    let h = (x as u32)
        .wrapping_mul(0x9e37_79b1)
        .wrapping_add((y as u32).wrapping_mul(0x85eb_ca77));
    let h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    ((h >> 8) & 0xff) as f32 / 255.0 - 0.5
}

/// Load the embedded metal plate and tone it for the dark theme.
pub fn metallic_plate() -> ColorImage {
    let fallback = || ColorImage::filled([8, 8], Color32::from_rgb(0x28, 0x34, 0x39));
    let Ok(image) = image::load_from_memory(include_bytes!("../assets/metallic.png")) else {
        return fallback();
    };
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    let mut pixels = Vec::with_capacity((width * height) as usize);

    for (x, y, pixel) in image.enumerate_pixels() {
        let [r, g, b, _] = pixel.0;
        let noise = dither(x as usize, y as usize);
        let channel =
            |value: u8, tint: f32| (tone(value) * tint + noise).round().clamp(0.0, 255.0) as u8;
        // A faint cool cast keeps the plate in the same steel-blue family as
        // the rest of the theme without hiding the original colour variation.
        pixels.push(Color32::from_rgb(
            channel(r, 0.955),
            channel(g, 1.0),
            channel(b, 1.055),
        ));
    }

    ColorImage::new([width as usize, height as usize], pixels)
}

/// Tone-map the embedded Metallica cover so it can sit behind the GUI without
/// hiding text. The orange field, black rays and red fist stay recognisable,
/// but the whole image is compressed into a dark, ember-like range.
pub fn metallica_cover() -> Option<ColorImage> {
    let image = image::load_from_memory(include_bytes!("../assets/metallica.png"))
        .ok()?
        .to_rgba8();
    let (width, height) = image.dimensions();
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for (x, y, pixel) in image.enumerate_pixels() {
        let [r, g, b, _] = pixel.0;
        let noise = dither(x as usize, y as usize);
        let channel = |value: u8| {
            (4.0 + (value as f32 / 255.0).powf(1.15) * 80.0 + noise).clamp(0.0, 255.0) as u8
        };
        pixels.push(Color32::from_rgb(channel(r), channel(g), channel(b)));
    }
    Some(ColorImage::new([width as usize, height as usize], pixels))
}

#[cfg(test)]
mod tests {
    use super::{metallic_plate, metallica_cover};

    #[test]
    fn plate_is_dark_and_detailed() {
        let image = metallic_plate();
        assert!(image.width() > 64 && image.height() > 64);
        assert_eq!(image.width(), image.height());

        let luminance: Vec<f32> = image
            .pixels()
            .iter()
            .map(|c| c.r() as f32 * 0.2126 + c.g() as f32 * 0.7152 + c.b() as f32 * 0.0722)
            .collect();
        let min = luminance.iter().copied().fold(f32::MAX, f32::min);
        let max = luminance.iter().copied().fold(f32::MIN, f32::max);
        let mean = luminance.iter().sum::<f32>() / luminance.len() as f32;
        let variance = luminance
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f32>()
            / luminance.len() as f32;

        assert!(max - min > 50.0, "plate is too flat: {min}..{max}");
        assert!(
            variance.sqrt() > 8.0,
            "plate lacks detail: stddev {variance}"
        );
        assert!((20.0..80.0).contains(&mean), "plate tone is wrong: {mean}");
    }

    #[test]
    fn metallica_cover_is_dark_but_keeps_its_colours() {
        let image = metallica_cover().expect("embedded cover");
        assert!(image.width() >= 400 && image.height() >= 400);

        let mean = image
            .pixels()
            .iter()
            .map(|c| c.r() as f32 * 0.2126 + c.g() as f32 * 0.7152 + c.b() as f32 * 0.0722)
            .sum::<f32>()
            / image.pixels().len() as f32;
        assert!(mean < 45.0, "cover is too bright: {mean}");

        let has_warm_pixels = image
            .pixels()
            .iter()
            .any(|c| c.r() as u16 > c.b() as u16 + 18 && c.r() > 24);
        assert!(has_warm_pixels, "cover lost its orange/red tones");
    }
}
