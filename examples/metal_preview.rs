//! Writes the tone-mapped metallic plate to `target/metal-preview.png` for
//! visual inspection while tuning the Metallic Dark theme.

fn main() {
    let image = pusa::metal::metallic_plate();
    let width = image.width() as u32;
    let height = image.height() as u32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for pixel in image.pixels() {
        rgba.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), 255]);
    }
    let image = image::RgbaImage::from_raw(width, height, rgba).unwrap();
    let path = std::path::Path::new("target").join("metal-preview.png");
    image.save(&path).unwrap();
    println!("wrote {}", path.display());
}
