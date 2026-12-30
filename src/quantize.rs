//! Reducing a picture to 256 colours for the animation format.
//!
//! The screen shows RGB565, so there are at most 65,536 colours to start from. That makes a plain
//! table over all of them the simplest way to count colours and to look up the result.

use image::RgbImage;

use crate::encode::rgb565;

pub const COLORS: usize = 256;

/// A picture as palette numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    /// At most [`COLORS`] RGB565 colours.
    pub palette: Vec<u16>,
    /// One palette number per pixel.
    pub indices: Vec<u8>,
}

/// All pixels that share one RGB565 colour.
#[derive(Clone, Copy, Default)]
struct Bin {
    color: u16,
    count: u32,
    sum: [u32; 3],
}

impl Bin {
    fn mean(&self, channel: usize) -> f32 {
        self.sum[channel] as f32 / self.count as f32
    }
    fn means(&self) -> [f32; 3] {
        [0, 1, 2].map(|c| self.mean(c))
    }
}

/// Totals over a group of bins, from which its average and its error follow.
#[derive(Clone, Copy, Default)]
struct Stats {
    count: f64,
    sum: [f64; 3],
    squares: f64,
}

impl Stats {
    fn add(&mut self, bin: &Bin) {
        let count = f64::from(bin.count);
        self.count += count;
        for channel in 0..3 {
            let sum = f64::from(bin.sum[channel]);
            self.sum[channel] += sum;
            self.squares += sum * sum / count;
        }
    }

    fn minus(&self, other: &Self) -> Self {
        Self {
            count: self.count - other.count,
            sum: [0, 1, 2].map(|c| self.sum[c] - other.sum[c]),
            squares: self.squares - other.squares,
        }
    }

    /// Total squared distance to the average colour.
    fn error(&self) -> f64 {
        let square_of_sums: f64 = self.sum.iter().map(|s| s * s).sum();
        self.squares - square_of_sums / self.count
    }
}

/// The best way to split a group of bins in two.
struct Split {
    channel: usize,
    /// Number of bins in the first part, once sorted by `channel`.
    at: usize,
    /// How much error the split removes.
    gain: f64,
}

fn best_split(bins: &mut [Bin]) -> Option<Split> {
    let mut total = Stats::default();
    bins.iter().for_each(|bin| total.add(bin));
    let mut best: Option<Split> = None;
    for channel in 0..3 {
        sort_by_channel(bins, channel);
        let mut left = Stats::default();
        for (i, bin) in bins[..bins.len() - 1].iter().enumerate() {
            left.add(bin);
            let gain = total.error() - left.error() - total.minus(&left).error();
            if best.as_ref().is_none_or(|b| gain > b.gain) {
                best = Some(Split {
                    channel,
                    at: i + 1,
                    gain,
                });
            }
        }
    }
    best
}

fn sort_by_channel(bins: &mut [Bin], channel: usize) {
    // The colour as second key makes the order, and so the result, always the same.
    bins.sort_unstable_by(|a, b| {
        a.mean(channel)
            .total_cmp(&b.mean(channel))
            .then(a.color.cmp(&b.color))
    });
}

/// Choose a palette for `img` and express every pixel in it.
///
/// Pictures with up to 256 different RGB565 colours keep all of them. Otherwise the colours start
/// as one group, and the split that removes the most error is made until there are 256 groups.
pub fn quantize(img: &RgbImage) -> Indexed {
    let mut table = vec![Bin::default(); 1 << 16];
    for pixel in img.pixels() {
        let bin = &mut table[usize::from(rgb565(pixel.0))];
        bin.count += 1;
        for (sum, &value) in bin.sum.iter_mut().zip(&pixel.0) {
            *sum += u32::from(value);
        }
    }
    let mut bins: Vec<Bin> = (0..=u16::MAX)
        .zip(table)
        .filter(|(_, bin)| bin.count > 0)
        .map(|(color, bin)| Bin { color, ..bin })
        .collect();

    let palette: Vec<u16> = if bins.len() <= COLORS {
        bins.iter().map(|bin| bin.color).collect()
    } else {
        split_into_groups(&mut bins)
            .into_iter()
            .map(average)
            .collect()
    };

    let expanded: Vec<[f32; 3]> = palette
        .iter()
        .map(|&c| crate::encode::rgb888(c).map(f32::from))
        .collect();
    let mut nearest = vec![0u8; 1 << 16];
    for bin in &bins {
        let color = bin.means();
        let distance = |p: &[f32; 3]| -> f32 { (0..3).map(|c| (p[c] - color[c]).powi(2)).sum() };
        let exact = palette.iter().position(|&p| p == bin.color);
        let best = exact.or_else(|| {
            (0..palette.len())
                .min_by(|&a, &b| distance(&expanded[a]).total_cmp(&distance(&expanded[b])))
        });
        nearest[usize::from(bin.color)] = best.unwrap_or(0) as u8;
    }
    let indices = img
        .pixels()
        .map(|p| nearest[usize::from(rgb565(p.0))])
        .collect();
    Indexed { palette, indices }
}

fn split_into_groups(bins: &mut [Bin]) -> Vec<&mut [Bin]> {
    let first = best_split(bins);
    let mut groups = vec![(bins, first)];
    while groups.len() < COLORS {
        let gain = |split: &Option<Split>| split.as_ref().map_or(0.0, |s| s.gain);
        let Some(i) =
            (0..groups.len()).max_by(|&a, &b| gain(&groups[a].1).total_cmp(&gain(&groups[b].1)))
        else {
            break;
        };
        let (group, split) = groups.swap_remove(i);
        let Some(Split { channel, at, .. }) = split else {
            groups.push((group, None));
            break;
        };
        sort_by_channel(group, channel);
        let (left, right) = group.split_at_mut(at);
        for part in [left, right] {
            let split = best_split(part);
            groups.push((part, split));
        }
    }
    groups.into_iter().map(|(group, _)| group).collect()
}

fn average(group: &mut [Bin]) -> u16 {
    let count: u32 = group.iter().map(|bin| bin.count).sum();
    rgb565([0, 1, 2].map(|c| (group.iter().map(|bin| bin.sum[c]).sum::<u32>() / count) as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::rgb888;
    use image::Rgb;

    #[test]
    fn few_colours_are_kept_exactly() {
        let img = RgbImage::from_fn(16, 16, |x, y| Rgb([x as u8 * 16, y as u8 * 16, 0]));
        let out = quantize(&img);
        for (pixel, &index) in img.pixels().zip(&out.indices) {
            assert_eq!(out.palette[usize::from(index)], rgb565(pixel.0));
        }
    }

    #[test]
    fn many_colours_stay_close() {
        let img = RgbImage::from_fn(320, 480, |x, y| {
            Rgb([
                (x * 255 / 319) as u8,
                (y * 255 / 479) as u8,
                ((x + y) * 255 / 798) as u8,
            ])
        });
        let out = quantize(&img);
        assert_eq!(out.palette.len(), COLORS);
        let error: f64 = img
            .pixels()
            .zip(&out.indices)
            .map(|(pixel, &i)| {
                let shown = rgb888(out.palette[usize::from(i)]);
                (0..3)
                    .map(|c| (f64::from(pixel[c]) - f64::from(shown[c])).powi(2))
                    .sum::<f64>()
            })
            .sum();
        let mean = error / (320.0 * 480.0 * 3.0);
        assert!(mean < 25.0, "mean squared error {mean}");
    }

    #[test]
    fn one_colour() {
        let out = quantize(&RgbImage::from_pixel(4, 4, Rgb([255, 0, 0])));
        assert_eq!(
            out,
            Indexed {
                palette: vec![0xF800],
                indices: vec![0; 16]
            }
        );
    }
}
