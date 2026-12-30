//! Lanczos scaling.
//!
//! This follows Pillow's `Resample.c` step by step, including its rounding, so pictures come out
//! exactly like they did in the Python version of this app.

use image::RgbaImage;

/// Lanczos window: three lobes on each side.
const SUPPORT: f64 = 3.0;
/// Fraction bits of the fixed-point weights: 32, minus 8 for the pixel, minus 2 because the
/// weights include negative ones and can overshoot.
const PRECISION: u32 = 32 - 8 - 2;

/// The part of a picture to scale, in pixels. `f32` because Pillow uses it here too.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f32,
    pub end: f32,
}

impl Span {
    pub fn full(size: u32) -> Self {
        Self {
            start: 0.0,
            end: size as f32,
        }
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

fn lanczos(x: f64) -> f64 {
    if (-SUPPORT..SUPPORT).contains(&x) {
        sinc(x) * sinc(x / SUPPORT)
    } else {
        0.0
    }
}

/// Which source pixels make up one output pixel, and how much each counts.
struct Weights {
    first: usize,
    weights: Vec<i32>,
}

fn weights(in_size: u32, span: Span, out_size: u32) -> Vec<Weights> {
    let scale = f64::from(span.end - span.start) / f64::from(out_size);
    let filter_scale = scale.max(1.0); // widen the filter when shrinking, or details alias
    let support = SUPPORT * filter_scale;
    let inverse = 1.0 / filter_scale;
    (0..out_size)
        .map(|i| {
            let center = f64::from(span.start) + (f64::from(i) + 0.5) * scale;
            // `as` cuts off the fraction like a C cast, and turns negative numbers into 0.
            let first = (center - support + 0.5) as usize;
            let last = ((center + support + 0.5) as usize).min(in_size as usize);
            let raw: Vec<f64> = (first..last)
                .map(|x| lanczos((x as f64 - center + 0.5) * inverse))
                .collect();
            let sum: f64 = raw.iter().sum();
            let sum = if sum == 0.0 { 1.0 } else { sum };
            let one = f64::from(1 << PRECISION);
            // f64::round rounds halves away from zero, like the original's +-0.5 and cast.
            let weights = raw.iter().map(|w| (w / sum * one).round() as i32).collect();
            Weights { first, weights }
        })
        .collect()
}

/// Weighted sum of RGBA pixels.
fn blend<'a>(pixels: impl Iterator<Item = &'a [u8; 4]>, weights: &[i32]) -> [u8; 4] {
    let mut sums = [1 << (PRECISION - 1); 4];
    for (pixel, weight) in pixels.zip(weights) {
        for (sum, &channel) in sums.iter_mut().zip(pixel) {
            *sum += i32::from(channel) * weight;
        }
    }
    sums.map(|sum| (sum >> PRECISION).clamp(0, 255) as u8)
}

/// Scale the part `x` by `y` of `img` to `width` x `height`.
pub fn resize(img: &RgbaImage, x: Span, y: Span, width: u32, height: u32) -> RgbaImage {
    let (in_w, in_h) = img.dimensions();
    let same_width = width == in_w && x == Span::full(in_w);
    let same_height = height == in_h && y == Span::full(in_h);
    if same_width && same_height {
        return img.clone();
    }

    // Scale with premultiplied alpha, or the hidden colour of transparent pixels bleeds out.
    let (pixels, _) = img.as_raw().as_chunks::<4>();
    let mut pixels: Vec<[u8; 4]> = pixels.iter().map(premultiply).collect();

    let across = |pixels: Vec<[u8; 4]>| -> Vec<[u8; 4]> {
        let columns = weights(in_w, x, width);
        pixels
            .chunks_exact(in_w as usize)
            .flat_map(|row| {
                columns
                    .iter()
                    .map(|c| blend(row[c.first..].iter(), &c.weights))
            })
            .collect()
    };
    let down = |pixels: Vec<[u8; 4]>, row_len: usize| -> Vec<[u8; 4]> {
        weights(in_h, y, height)
            .iter()
            .flat_map(|r| {
                let rows = &pixels[r.first * row_len..];
                (0..row_len).map(|x| blend(rows[x..].iter().step_by(row_len), &r.weights))
            })
            .collect()
    };
    // Start with the direction that leaves less work for the other one. Each pass rounds, so
    // the order has to be Pillow's for the result to be the same.
    let less_height = i64::from(in_h) - i64::from(height);
    let less_width = i64::from(in_w) - i64::from(width);
    let down_first = less_height > 0 && less_height > less_width * 2;
    if down_first && !same_height {
        pixels = down(pixels, in_w as usize);
    }
    if !same_width {
        pixels = across(pixels);
    }
    if !down_first && !same_height {
        pixels = down(pixels, width as usize);
    }

    let bytes = pixels.iter().flat_map(unpremultiply).collect();
    RgbaImage::from_raw(width, height, bytes).expect("one pixel was made for each position")
}

/// `a * b / 255`, rounded.
fn mul_div_255(a: u8, b: u8) -> u8 {
    let t = u32::from(a) * u32::from(b) + 128;
    (((t >> 8) + t) >> 8) as u8
}

fn premultiply(&[r, g, b, a]: &[u8; 4]) -> [u8; 4] {
    [mul_div_255(r, a), mul_div_255(g, a), mul_div_255(b, a), a]
}

fn unpremultiply(&[r, g, b, a]: &[u8; 4]) -> [u8; 4] {
    if a == 0 || a == 255 {
        return [r, g, b, a];
    }
    let undo = |c: u8| (255 * u32::from(c) / u32::from(a)).min(255) as u8;
    [undo(r), undo(g), undo(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn flat_colour_stays_flat(
            w in 1u32..50, h in 1u32..50, out_w in 1u32..60, out_h in 1u32..60, rgb: [u8; 3],
        ) {
            let color = Rgba([rgb[0], rgb[1], rgb[2], 255]);
            let img = RgbaImage::from_pixel(w, h, color);
            let out = resize(&img, Span::full(w), Span::full(h), out_w, out_h);
            prop_assert_eq!(out.dimensions(), (out_w, out_h));
            prop_assert!(out.pixels().all(|&p| p == color));
        }
    }
}
