//! Procedural brushed-metal texture for the Metallic Dark theme.
//!
//! The texture is generated once, in memory, so the build stays a single
//! executable. It layers a directional brushed finish, clouded reflections,
//! circular machining marks, hairlines, scratches and micro-pitting into a
//! dark gunmetal plate. Colours stay in the same steel-blue range as the PUSA
//! icon.

use eframe::egui::{Color32, ColorImage};

struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    fn next_u32(&mut self) -> u32 {
        // xorshift32: cheap and deterministic, plenty for a static texture.
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.f32()
    }
}

fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    h
}

fn hash2(x: u32, y: u32, seed: u32) -> u32 {
    mix(x
        .wrapping_mul(0x9e37_79b1)
        .wrapping_add(y.wrapping_mul(0x85eb_ca77))
        .wrapping_add(seed.wrapping_mul(0xc2b2_ae3d)))
}

fn hash01(x: u32, y: u32, seed: u32) -> f32 {
    (hash2(x, y, seed) >> 8) as f32 / 16_777_216.0
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge0 == edge1 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let xi = x.floor();
    let yi = y.floor();
    let xf = smooth(x - xi);
    let yf = smooth(y - yi);
    let x0 = xi as i32 as u32;
    let y0 = yi as i32 as u32;
    let a = hash01(x0, y0, seed);
    let b = hash01(x0.wrapping_add(1), y0, seed);
    let c = hash01(x0, y0.wrapping_add(1), seed);
    let d = hash01(x0.wrapping_add(1), y0.wrapping_add(1), seed);
    lerp(lerp(a, b, xf), lerp(c, d, xf), yf)
}

fn fbm(x: f32, y: f32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut norm = 0.0;
    let mut amp = 0.5;
    let mut fx = x;
    let mut fy = y;
    for octave in 0..octaves {
        sum += amp * value_noise(fx, fy, seed.wrapping_add(octave * 131));
        norm += amp;
        amp *= 0.5;
        fx *= 2.03;
        fy *= 2.03;
    }
    sum / norm
}

fn add_pixel(buf: &mut [[f32; 3]], size: usize, x: i32, y: i32, delta: f32) {
    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
        return;
    }
    let index = y as usize * size + x as usize;
    for channel in &mut buf[index] {
        *channel += delta;
    }
}

fn add_dot(buf: &mut [[f32; 3]], size: usize, cx: f32, cy: f32, radius: f32, delta: f32) {
    let left = (cx - radius).floor() as i32;
    let right = (cx + radius).ceil() as i32;
    let top = (cy - radius).floor() as i32;
    let bottom = (cy + radius).ceil() as i32;
    for y in top..=bottom {
        for x in left..=right {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d2 = dx * dx + dy * dy;
            if d2 > radius * radius {
                continue;
            }
            let falloff = 1.0 - (d2.sqrt() / radius).min(1.0);
            add_pixel(buf, size, x, y, delta * falloff);
        }
    }
}

struct Scratch {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    len: f32,
    width: i32,
    delta: f32,
}

fn draw_scratch(buf: &mut [[f32; 3]], size: usize, scratch: &Scratch) {
    let steps = (scratch.len * 1.4).max(1.0) as usize;
    let nx = -scratch.dy;
    let ny = scratch.dx;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        // Fade the ends so scratches do not look like straight wires.
        let fade = (1.0 - ((t - 0.5).abs() * 2.0).powi(3)).max(0.08);
        let cx = scratch.x + scratch.dx * scratch.len * t;
        let cy = scratch.y + scratch.dy * scratch.len * t;
        for offset in -scratch.width..=scratch.width {
            let weight = 1.0 - offset.abs() as f32 / (scratch.width as f32 + 1.0);
            let x = (cx + nx * offset as f32).round() as i32;
            let y = (cy + ny * offset as f32).round() as i32;
            add_pixel(buf, size, x, y, scratch.delta * fade * weight);
        }
    }
}

/// The PUSA icon, decoded once and turned into a small luminance mask used for
/// a ghosted, embossed emblem in the metal plate.
struct Emblem {
    width: usize,
    height: usize,
    // r, g, b, height (luminance * alpha)
    pixels: Vec<[f32; 4]>,
}

fn emblem() -> Option<&'static Emblem> {
    use std::sync::OnceLock;

    static EMBLEM: OnceLock<Option<Emblem>> = OnceLock::new();
    EMBLEM
        .get_or_init(|| {
            let image = image::load_from_memory(include_bytes!("../assets/PUSA.png")).ok()?;
            let image = image.to_rgba8();
            let (width, height) = image.dimensions();
            let mut pixels = Vec::with_capacity((width * height) as usize);
            for pixel in image.pixels() {
                let [r, g, b, a] = pixel.0;
                let alpha = a as f32 / 255.0;
                let lum = (r as f32 * 0.2126 + g as f32 * 0.7152 + b as f32 * 0.0722) / 255.0;
                pixels.push([
                    r as f32 * alpha,
                    g as f32 * alpha,
                    b as f32 * alpha,
                    lum * alpha,
                ]);
            }
            Some(Emblem {
                width: width as usize,
                height: height as usize,
                pixels,
            })
        })
        .as_ref()
}

fn sample_emblem(emblem: &Emblem, x: f32, y: f32) -> [f32; 4] {
    let w = emblem.width as f32;
    let h = emblem.height as f32;
    let x = x.clamp(0.0, w - 1.0);
    let y = y.clamp(0.0, h - 1.0);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(emblem.width - 1);
    let y1 = (y0 + 1).min(emblem.height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;

    let at = |px: usize, py: usize| emblem.pixels[py * emblem.width + px];
    let a = at(x0, y0);
    let b = at(x1, y0);
    let c = at(x0, y1);
    let d = at(x1, y1);

    let mut out = [0.0; 4];
    for channel in 0..4 {
        let top = lerp(a[channel], b[channel], fx);
        let bottom = lerp(c[channel], d[channel], fx);
        out[channel] = lerp(top, bottom, fy);
    }
    out
}

/// Stamp the icon as a faint relief: silhouette edges catch the light while
/// the body of the gears tints the steel very slightly blue and green.
fn apply_emblem(buf: &mut [[f32; 3]], size: usize) {
    let Some(emblem) = emblem() else {
        return;
    };
    let sf = size as f32;
    let extent = sf * 1.04;
    let offset = (sf - extent) * 0.5;
    let scale = emblem.width as f32 / extent;
    let sample = |x: f32, y: f32| sample_emblem(emblem, x * scale, y * scale);

    for y in 0..size {
        for x in 0..size {
            let lx = x as f32 - offset;
            let ly = y as f32 - offset;
            if lx < 0.0 || ly < 0.0 || lx >= extent || ly >= extent {
                continue;
            }
            let center = sample(lx, ly);
            if center[3] <= 0.002 {
                continue;
            }

            // Light from the upper left: compare a neighbouring sample on each
            // side to get a shaded relief rather than a flat pasted image.
            let light = sample(lx - 2.2, ly - 2.2);
            let shade = sample(lx + 2.2, ly + 2.2);
            let broad_light = sample(lx - 6.0, ly - 6.0);
            let broad_shade = sample(lx + 6.0, ly + 6.0);

            let edge = (light[3] - shade[3]) * 0.85 + (broad_light[3] - broad_shade[3]) * 0.5;
            let relief = (center[3] - 0.12).max(0.0) * 6.5;
            let tint = 0.07 * center[3];
            let index = y * size + x;
            buf[index][0] += edge + relief + center[0] * tint;
            buf[index][1] += edge + relief + center[1] * tint;
            buf[index][2] += edge + relief + center[2] * tint;
        }
    }
}

fn draw_rivet(buf: &mut [[f32; 3]], size: usize, cx: f32, cy: f32, radius: f32) {
    let left = (cx - radius).floor() as i32;
    let right = (cx + radius).ceil() as i32;
    let top = (cy - radius).floor() as i32;
    let bottom = (cy + radius).ceil() as i32;
    for y in top..=bottom {
        for x in left..=right {
            let dx = (x as f32 + 0.5 - cx) / radius;
            let dy = (y as f32 + 0.5 - cy) / radius;
            let d2 = dx * dx + dy * dy;
            if d2 > 1.0 {
                continue;
            }
            let d = d2.sqrt();
            let dome = (1.0 - d2).max(0.0).sqrt();

            // Recessed rim around a slightly domed head.
            let mut delta = dome * 7.0 - smoothstep(0.66, 0.82, d) * 16.0;
            if d > 0.82 {
                delta += 7.0;
            }

            // Light from the upper left, shadow to the lower right.
            let hx = dx + 0.28;
            let hy = dy + 0.28;
            delta += (-(hx * hx + hy * hy) / 0.10).exp() * 20.0;
            let sx = dx - 0.30;
            let sy = dy - 0.30;
            delta -= (-(sx * sx + sy * sy) / 0.10).exp() * 15.0;

            // Diagonal screw slot with a bright lower lip.
            let slot = (dx * 0.707 + dy * 0.707).abs();
            if slot < 0.075 && dx.abs() < 0.58 {
                delta -= 16.0;
            } else if (slot - 0.11).abs() < 0.025 && dx.abs() < 0.58 {
                delta += 9.0;
            }

            add_pixel(buf, size, x, y, delta);
        }
    }
}

/// Generate the brushed-metal plate used behind the Metallic Dark UI.
pub fn brushed_metal(size: usize) -> ColorImage {
    let size = size.max(96);
    let sf = size as f32;
    let mut rng = Rng::new(0x5055_5341); // "PUSA"
    let mut buf = vec![[0.0f32; 3]; size * size];

    // ------------------------------------------------------------------
    // Base plate: directional lighting, clouded reflections and the fine
    // horizontal grain of a brushed finish.
    // ------------------------------------------------------------------
    for y in 0..size {
        let v = (y as f32 + 0.5) / sf;
        for x in 0..size {
            let u = (x as f32 + 0.5) / sf;

            let cloud = fbm(u * 2.4, v * 2.4, 11, 5);
            let mid = fbm(u * 6.8, v * 6.8, 29, 4);
            // Stretched along x, tight along y: reads as a brushed finish.
            let brush = value_noise(u * 1.4, v * 290.0, 71) * 0.62
                + value_noise(u * 10.0, v * 760.0, 83) * 0.38;
            let micro = hash01(x as u32, y as u32, 97);

            let mut lum = 43.0;
            lum += (1.0 - u) * 13.0 + (1.0 - v) * 10.0;
            lum += (cloud - 0.5) * 16.0;
            lum += (mid - 0.5) * 8.0;
            lum += (brush - 0.5) * 24.0;
            lum += (micro - 0.5) * 4.5;

            // Broad diagonal reflection across the plate, plus a thinner
            // secondary sweep near the lower right.
            let diagonal = 0.66 * u + 0.34 * v;
            let band = 1.0 - ((diagonal - 0.43).abs() / 0.16).min(1.0);
            lum += band * band * 18.0;
            let band2 = 1.0 - ((diagonal - 0.79).abs() / 0.10).min(1.0);
            lum += band2 * band2 * 6.0;

            // Circular machining marks, centred roughly where the large gear
            // sits in the icon.
            let rx = u - 0.34;
            let ry = v - 0.42;
            let radius = (rx * rx + ry * ry).sqrt();
            let ring = (radius * 300.0).sin() * 0.5 + 0.5;
            let fade = (1.0 - (radius / 0.62).min(1.0)).powi(2);
            lum += (ring - 0.5) * 4.5 * fade;

            // Darken the outer edges into a soft vignette.
            let edge = (u - 0.5).abs().max((v - 0.5).abs()) * 2.0;
            lum -= smoothstep(0.58, 1.0, edge) * 11.0;

            // Cool steel with faint blue/green reflections borrowed from the
            // two gears in the icon.
            let blue_distance = ((u - 0.16).powi(2) + (v - 0.22).powi(2)).sqrt();
            let green_distance = ((u - 0.84).powi(2) + (v - 0.82).powi(2)).sqrt();
            let blue = 1.0 - smoothstep(0.0, 0.68, blue_distance);
            let green = 1.0 - smoothstep(0.0, 0.70, green_distance);

            buf[y * size + x] = [
                lum - green * 2.0 + blue * 0.8,
                lum + green * 3.0 + blue * 1.0,
                lum + green * 1.0 + blue * 4.2,
            ];
        }
    }

    // ------------------------------------------------------------------
    // Detail pass: long hairlines, short brushing marks, scratches and pits.
    // ------------------------------------------------------------------
    for index in 0..6200 {
        let long = index % 8 == 0;
        let angle = if index % 83 == 0 {
            std::f32::consts::FRAC_PI_2 + rng.range(-0.03, 0.03)
        } else {
            rng.range(-0.018, 0.018)
        };
        let len = if long {
            rng.range(360.0, 1040.0)
        } else {
            rng.range(24.0, 320.0)
        };
        let delta = if rng.f32() < 0.5 {
            rng.range(2.0, 10.0)
        } else {
            rng.range(-9.0, -1.0)
        };
        let scratch = Scratch {
            x: rng.range(-80.0, sf),
            y: rng.range(0.0, sf),
            dx: angle.cos(),
            dy: angle.sin(),
            len,
            width: if index % 31 == 0 { 1 } else { 0 },
            delta,
        };
        draw_scratch(&mut buf, size, &scratch);
    }

    // A handful of deeper scratches, kept understated so the plate still
    // reads as brushed metal rather than scratched plastic.
    for _ in 0..48 {
        let angle = rng.range(-0.35, 0.35);
        let scratch = Scratch {
            x: rng.range(0.0, sf),
            y: rng.range(0.0, sf),
            dx: angle.cos(),
            dy: angle.sin(),
            len: rng.range(40.0, 190.0),
            width: 0,
            delta: if rng.f32() < 0.5 {
                rng.range(7.0, 16.0)
            } else {
                rng.range(-16.0, -6.0)
            },
        };
        draw_scratch(&mut buf, size, &scratch);
    }

    // Micro-pitting: dark pores and a few polished specks.
    for _ in 0..3400 {
        let radius = rng.range(0.6, 1.9);
        let delta = if rng.f32() < 0.78 {
            rng.range(-16.0, -4.0)
        } else {
            rng.range(3.0, 10.0)
        };
        add_dot(
            &mut buf,
            size,
            rng.range(0.0, sf),
            rng.range(0.0, sf),
            radius,
            delta,
        );
    }

    apply_emblem(&mut buf, size);

    // Raised rivets in the corners, as if the plate is bolted into a bezel.
    let rivet_radius = (sf * 0.011).clamp(6.0, 15.0);
    for (u, v) in [(0.045, 0.06), (0.955, 0.06), (0.045, 0.94), (0.955, 0.94)] {
        draw_rivet(&mut buf, size, u * sf, v * sf, rivet_radius);
    }

    // Crisp bevelled edge: light catches the top and left, shadow falls on the
    // bottom and right, with a dark seam just inside the highlight.
    let bevel = (sf * 0.006).clamp(3.0, 7.0);
    for y in 0..size {
        for x in 0..size {
            let top = y as f32;
            let left = x as f32;
            let bottom = (size - 1 - y) as f32;
            let right = (size - 1 - x) as f32;
            let mut delta = 0.0;
            if top < bevel {
                delta += (1.0 - top / bevel) * 14.0;
            }
            if left < bevel {
                delta += (1.0 - left / bevel) * 14.0;
            }
            if bottom < bevel {
                delta -= (1.0 - bottom / bevel) * 16.0;
            }
            if right < bevel {
                delta -= (1.0 - right / bevel) * 16.0;
            }
            let seam = bevel + 1.5;
            if (top - seam).abs() < 0.75 || (left - seam).abs() < 0.75 {
                delta -= 7.0;
            }
            if (bottom - seam).abs() < 0.75 || (right - seam).abs() < 0.75 {
                delta += 5.0;
            }
            if delta != 0.0 {
                add_pixel(&mut buf, size, x as i32, y as i32, delta);
            }
        }
    }

    let pixels = buf
        .into_iter()
        .map(|rgb| {
            // Keep the plate dark enough for body text while preserving the
            // brushed highlights and the etched emblem.
            let channel = |value: f32| (value * 0.80).round().clamp(0.0, 255.0) as u8;
            Color32::from_rgb(channel(rgb[0]), channel(rgb[1]), channel(rgb[2]))
        })
        .collect();

    ColorImage::new([size, size], pixels)
}

#[cfg(test)]
mod tests {
    use super::brushed_metal;

    #[test]
    fn texture_has_visible_detail() {
        let image = brushed_metal(192);
        assert_eq!(image.size(), [192, 192]);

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

        assert!(max - min > 60.0, "texture is too flat: {min}..{max}");
        assert!(
            variance.sqrt() > 7.0,
            "texture lacks detail: stddev {variance}"
        );
        assert!(mean < 90.0, "texture is too bright: {mean}");
    }
}
