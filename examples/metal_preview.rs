//! Writes the procedural metallic plate to `target/metal-preview.png` for
//! visual inspection while tuning the Metallic Dark theme.

fn main() {
    let size = 1024;
    let image = pusa::metal::brushed_metal(size);
    let mut rgba = Vec::with_capacity(size * size * 4);
    for pixel in image.pixels() {
        rgba.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), 255]);
    }
    let image = image::RgbaImage::from_raw(size as u32, size as u32, rgba).unwrap();
    let path = std::path::Path::new("target").join("metal-preview.png");
    image.save(&path).unwrap();
    println!("wrote {}", path.display());
}
