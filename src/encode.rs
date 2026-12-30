//! Turning pictures into the bytes the L99 screen stores in flash.
//!
//! Still picture (at [`Slot::Picture`]):
//! ```text
//! u32 pixel_bytes | u16 width | u16 height | u8 0x00 | u16 crc16(pixels) | RGB565 pixels
//! ```
//! Animation (at [`Slot::Animation`]):
//! ```text
//! table: one 20-byte entry per frame
//!     u32 frame_offset | u32 body_size | u16 w | u16 h | u8 0x03 | u8 frame_count
//!     | u16 0 | u16 delay_ms | u16 crc16(body)
//! body: per frame
//!     "LT" | u16 w | u16 h | u8 0x01 | u8 0x03 | u32 frame_size | u32 pixel_count
//!     | 256 x RGB565 palette | w*h palette numbers
//! ```
//! All integers are little-endian; crc16 is CRC-16/MODBUS.

use anyhow::{Result, ensure};
use image::{Rgb, RgbImage, RgbaImage, imageops};

use crate::protocol::crc16;
use crate::quantize::{COLORS, Indexed, quantize};
use crate::resample::{Span, resize};
use crate::source::Source;

/// Size of the keyboard's screen.
pub const W: u32 = 320;
pub const H: u32 = 480;

/// The official software sends 15 frames. Flash beyond that is untested: other data of the
/// firmware may follow the animation.
pub const MAX_FRAMES: usize = 15;
/// The format counts frames in one byte.
pub const FORMAT_MAX_FRAMES: usize = 255;
const MIN_DELAY_MS: u32 = 20;

/// How a picture of another shape is made to fit the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Fit {
    /// Fill the screen and crop what is left over
    #[default]
    Cover,
    /// Show the whole picture with black bars
    Contain,
    /// Ignore the picture's shape
    Stretch,
}

/// Clockwise rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Rotation {
    #[default]
    #[value(name = "0")]
    None,
    #[value(name = "90")]
    Right,
    #[value(name = "180")]
    Half,
    #[value(name = "270")]
    Left,
}

/// The two places in flash the keyboard shows pictures from. Writing one keeps the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Picture,
    Animation,
}

impl Slot {
    /// Flash address, as used by the official software.
    pub fn address(self) -> u32 {
        match self {
            Self::Picture => 0x041E_0000,
            Self::Animation => 0x0424_0000,
        }
    }
}

/// Something ready to be sent to the keyboard.
#[derive(Debug, Clone)]
pub struct Upload {
    pub slot: Slot,
    /// The bytes to store at the slot's address.
    pub data: Vec<u8>,
    /// What the screen will show, in its real colours.
    pub frames: Vec<RgbImage>,
    /// Play time of each frame in milliseconds.
    pub delays: Vec<u16>,
}

impl Upload {
    /// The file (or its first frame) as a still picture.
    pub fn still(source: &Source, fit: Fit, rotation: Rotation) -> Result<Self> {
        let picture = fit_to_screen(source.first_frame()?, fit, rotation);
        let colors: Vec<u16> = picture.pixels().map(|p| rgb565(p.0)).collect();
        Ok(Self {
            slot: Slot::Picture,
            data: still_data(&colors),
            frames: vec![shown(colors.iter().copied())],
            delays: vec![0],
        })
    }

    /// The file as an animation of at most `max_frames` frames, picked evenly.
    /// `delay` replaces the file's own timing.
    pub fn animation(
        source: &Source,
        fit: Fit,
        rotation: Rotation,
        max_frames: usize,
        delay: Option<u32>,
    ) -> Result<Self> {
        let picks = pick_frames(&source.delays, max_frames);
        let numbers: Vec<usize> = picks.iter().map(|&(number, _)| number).collect();
        let delays: Vec<u16> = picks
            .iter()
            .map(|&(_, own)| delay.unwrap_or(own).clamp(MIN_DELAY_MS, u16::MAX.into()) as u16)
            .collect();
        let mut indexed = Vec::with_capacity(picks.len());
        source.for_frames(&numbers, |frame| {
            indexed.push(quantize(&fit_to_screen(frame, fit, rotation)));
            Ok(())
        })?;
        Ok(Self {
            slot: Slot::Animation,
            data: animation_data(&indexed, &delays)?,
            frames: indexed
                .iter()
                .map(|f| shown(f.indices.iter().map(|&i| f.palette[usize::from(i)])))
                .collect(),
            delays,
        })
    }

    /// Play time of one round in milliseconds.
    pub fn total_ms(&self) -> u32 {
        self.delays.iter().map(|&d| u32::from(d)).sum()
    }
}

pub fn rgb565([r, g, b]: [u8; 3]) -> u16 {
    u16::from(r >> 3) << 11 | u16::from(g >> 2) << 5 | u16::from(b >> 3)
}

/// The full-range colour a screen shows for an RGB565 value.
pub fn rgb888(color: u16) -> [u8; 3] {
    let (r, g, b) = (
        (color >> 11) as u8,
        (color >> 5 & 0x3F) as u8,
        (color & 0x1F) as u8,
    );
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

fn shown(colors: impl Iterator<Item = u16>) -> RgbImage {
    RgbImage::from_raw(W, H, colors.flat_map(rgb888).collect()).expect("one colour per pixel")
}

/// Rotate and scale a picture to exactly the size of the screen, on black.
pub fn fit_to_screen(img: RgbaImage, fit: Fit, rotation: Rotation) -> RgbImage {
    let img = match rotation {
        Rotation::None => img,
        Rotation::Right => imageops::rotate90(&img),
        Rotation::Half => imageops::rotate180(&img),
        Rotation::Left => imageops::rotate270(&img),
    };
    let (w, h) = img.dimensions();
    let (fw, fh) = (f64::from(w), f64::from(h));
    let screen_ratio = f64::from(W) / f64::from(H);
    let ratio = fw / fh;

    let (all_x, all_y) = (Span::full(w), Span::full(h));
    let scaled = match fit {
        Fit::Stretch => resize(&img, all_x, all_y, W, H),
        Fit::Cover => {
            let (crop_w, crop_h) = if ratio >= screen_ratio {
                (
                    if ratio == screen_ratio {
                        fw
                    } else {
                        screen_ratio * fh
                    },
                    fh,
                )
            } else {
                (fw, fw / screen_ratio)
            };
            resize(&img, centered(fw, crop_w), centered(fh, crop_h), W, H)
        }
        Fit::Contain => {
            let (out_w, out_h) = if ratio > screen_ratio {
                (W, (fh / fw * f64::from(W)).round_ties_even() as u32)
            } else {
                ((ratio * f64::from(H)).round_ties_even() as u32, H)
            };
            // A very thin picture can shrink to nothing: keep a line of it.
            resize(&img, all_x, all_y, out_w.max(1), out_h.max(1))
        }
    };

    let mut screen = RgbImage::new(W, H);
    let left = (W - scaled.width()) / 2;
    let top = (H - scaled.height()) / 2;
    for (x, y, pixel) in scaled.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        screen.put_pixel(left + x, top + y, Rgb([r, g, b].map(|c| over_black(c, a))));
    }
    screen
}

/// The middle part of length `part` out of `whole`.
fn centered(whole: f64, part: f64) -> Span {
    let start = (whole - part) * 0.5;
    Span {
        start: start as f32,
        end: (start + part) as f32,
    }
}

/// Blend a colour with transparency onto black, with 7 extra bits like Pillow does.
fn over_black(color: u8, alpha: u8) -> u8 {
    let t = u32::from(color) * u32::from(alpha) * 128 + (0x80 << 7);
    ((((t >> 8) + t) >> 8) >> 7) as u8
}

/// Pick at most `max` frames evenly. A picked frame also gets the play time of the ones left out
/// after it, so the animation keeps its speed. Returns frame numbers with their time.
fn pick_frames(delays: &[u32], max: usize) -> Vec<(usize, u32)> {
    let n = delays.len();
    if n <= max {
        return delays.iter().copied().enumerate().collect();
    }
    let start = |i: usize| ((i * n) as f64 / max as f64).round_ties_even() as usize;
    (0..max)
        .map(|i| {
            let (from, to) = (start(i), if i + 1 == max { n } else { start(i + 1) });
            (
                from,
                delays[from..to]
                    .iter()
                    .fold(0, |sum: u32, &d| sum.saturating_add(d)),
            )
        })
        .collect()
}

fn le16(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

/// The flash contents for a still picture of W x H RGB565 pixels.
pub fn still_data(pixels: &[u16]) -> Vec<u8> {
    let pixels: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
    let mut out = Vec::with_capacity(11 + pixels.len());
    le32(&mut out, pixels.len() as u32);
    le16(&mut out, W as u16);
    le16(&mut out, H as u16);
    out.push(0);
    le16(&mut out, crc16(&pixels));
    out.extend(pixels);
    out
}

/// The flash contents for an animation.
pub fn animation_data(frames: &[Indexed], delays: &[u16]) -> Result<Vec<u8>> {
    ensure!(
        (1..=FORMAT_MAX_FRAMES).contains(&frames.len()),
        "an animation needs 1 to {FORMAT_MAX_FRAMES} frames"
    );
    ensure!(frames.len() == delays.len(), "every frame needs a delay");

    let mut body = Vec::new();
    let mut sizes = Vec::with_capacity(frames.len());
    for frame in frames {
        let size = (16 + 2 * COLORS + frame.indices.len()) as u32;
        sizes.push(size);
        body.extend(b"LT");
        le16(&mut body, W as u16);
        le16(&mut body, H as u16);
        body.extend([0x01, 0x03]);
        le32(&mut body, size);
        le32(&mut body, frame.indices.len() as u32);
        let unused = std::iter::repeat(&0);
        for &color in frame.palette.iter().chain(unused).take(COLORS) {
            le16(&mut body, color);
        }
        body.extend(&frame.indices);
    }

    let crc = crc16(&body);
    let mut out = Vec::with_capacity(20 * frames.len() + body.len());
    let mut offset = 20 * frames.len() as u32;
    for (size, &delay) in sizes.into_iter().zip(delays) {
        le32(&mut out, offset);
        le32(&mut out, body.len() as u32);
        le16(&mut out, W as u16);
        le16(&mut out, H as u16);
        out.extend([0x03, frames.len() as u8]);
        le16(&mut out, 0);
        le16(&mut out, delay);
        le16(&mut out, crc);
        offset += size;
    }
    out.extend(body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use proptest::prelude::*;

    #[test]
    fn rgb565_round_trip() {
        for color in 0..=u16::MAX {
            assert_eq!(rgb565(rgb888(color)), color);
        }
        assert_eq!(rgb888(0xFFFF), [255; 3]);
    }

    #[test]
    fn still_layout() {
        let data = still_data(&vec![0x1234; (W * H) as usize]);
        assert_eq!(
            data[..9],
            [0x00, 0xB0, 0x04, 0x00, 0x40, 0x01, 0xE0, 0x01, 0x00]
        );
        assert_eq!(data[9..11], crc16(&data[11..]).to_le_bytes());
        assert_eq!(data[11..13], [0x34, 0x12]);
        assert_eq!(data.len(), 307_211); // as captured from the official software
    }

    #[test]
    fn animation_layout() {
        let frame = Indexed {
            palette: vec![7, 8],
            indices: vec![1; (W * H) as usize],
        };
        let data = animation_data(&[frame.clone(), frame], &[80, 90]).unwrap();
        let record = 154_128; // as captured from the official software
        assert_eq!(data.len(), 40 + 2 * record);
        let body = &data[40..];
        let entry = &data[20..40];
        assert_eq!(entry[..4], (40 + record as u32).to_le_bytes());
        assert_eq!(entry[4..8], (2 * record as u32).to_le_bytes());
        assert_eq!(entry[8..18], [0x40, 0x01, 0xE0, 0x01, 3, 2, 0, 0, 90, 0]);
        assert_eq!(entry[18..], crc16(body).to_le_bytes());
        assert_eq!(body[record..record + 8], *b"LT\x40\x01\xE0\x01\x01\x03");
        assert_eq!(body[16..22], [7, 0, 8, 0, 0, 0]);
        assert!(animation_data(&[], &[]).is_err());
    }

    #[test]
    fn long_animations_are_thinned_out_and_keep_their_length() {
        let delays: Vec<u32> = (1..=40).collect();
        let picks = pick_frames(&delays, 15);
        assert_eq!(picks.len(), 15);
        assert_eq!(picks[..3], [(0, 1 + 2 + 3), (3, 4 + 5), (5, 6 + 7 + 8)]);
        assert_eq!(picks.iter().map(|p| p.1).sum::<u32>(), delays.iter().sum());
        assert_eq!(pick_frames(&[50, 60], 15), [(0, 50), (1, 60)]);
    }

    #[test]
    fn contain_leaves_black_bars_and_cover_does_not() {
        let white = RgbaImage::from_pixel(640, 480, Rgba([255; 4]));
        let black = Rgb([0; 3]);
        let contained = fit_to_screen(white.clone(), Fit::Contain, Rotation::None);
        assert_eq!(*contained.get_pixel(0, 0), black);
        assert_eq!(*contained.get_pixel(0, 240), Rgb([255; 3]));
        for fit in [Fit::Cover, Fit::Stretch] {
            let filled = fit_to_screen(white.clone(), fit, Rotation::None);
            assert!(filled.pixels().all(|p| *p == Rgb([255; 3])));
        }
    }

    #[test]
    fn rotation_is_clockwise() {
        // Red on the left, blue on the right. Turned right, red is on top.
        let img = RgbaImage::from_fn(480, 320, |x, _| {
            Rgba(if x < 240 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        let out = fit_to_screen(img, Fit::Cover, Rotation::Right);
        assert_eq!(*out.get_pixel(160, 10), Rgb([255, 0, 0]));
        assert_eq!(*out.get_pixel(160, 470), Rgb([0, 0, 255]));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn any_shape_fits(w in 1u32..900, h in 1u32..900, fit in 0..3, alpha: u8) {
            let fit = [Fit::Cover, Fit::Contain, Fit::Stretch][fit as usize];
            let img = RgbaImage::from_pixel(w, h, Rgba([200, 100, 50, alpha]));
            prop_assert_eq!(fit_to_screen(img, fit, Rotation::Right).dimensions(), (W, H));
        }

        #[test]
        fn picks_are_ascending(delays in prop::collection::vec(1u32..1000, 1..600), max in 1usize..=255) {
            let picks = pick_frames(&delays, max);
            prop_assert_eq!(picks.len(), delays.len().min(max));
            prop_assert!(picks.is_sorted_by(|a, b| a.0 < b.0));
            prop_assert_eq!(picks.iter().map(|p| p.1).sum::<u32>(), delays.iter().sum::<u32>());
        }
    }
}
