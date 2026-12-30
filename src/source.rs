//! Reading pictures and animations from disk.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::{AnimationDecoder, Frames, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};

/// Play time of a frame that doesn't state one, in milliseconds.
const DEFAULT_DELAY: u32 = 100;

/// A picture or animation file that was found to be readable.
#[derive(Debug, Clone)]
pub struct Source {
    path: PathBuf,
    format: ImageFormat,
    /// Size of the original picture in pixels.
    pub width: u32,
    pub height: u32,
    /// Size of the file.
    pub bytes: u64,
    /// Play time of every frame in milliseconds. A still picture has one entry.
    pub delays: Vec<u32>,
}

impl Source {
    /// Look at a file. This decodes a whole animation once, to know its frames.
    pub fn open(path: &Path) -> Result<Self> {
        let bytes = path.metadata()?.len();
        // The contents decide the format, not the file name.
        let reader = ImageReader::open(path)?.with_guessed_format()?;
        let format = reader
            .format()
            .context("this is not a picture this app can read")?;
        let (width, height) = reader.into_dimensions()?;
        ensure!(width > 0 && height > 0, "the picture is empty");

        let mut source = Self {
            path: path.to_owned(),
            format,
            width,
            height,
            bytes,
            delays: Vec::new(),
        };
        if let Some(frames) = source.animation()? {
            for frame in frames {
                match frame {
                    Ok(frame) => source.delays.push(delay_ms(&frame)),
                    Err(e) if source.delays.is_empty() => return Err(e.into()),
                    // Cut off file: use the frames that are there.
                    Err(_) => break,
                }
            }
        }
        if source.delays.is_empty() {
            source.delays.push(DEFAULT_DELAY);
        }
        Ok(source)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_animated(&self) -> bool {
        self.delays.len() > 1
    }

    /// Short name of the file type, from the contents: "JPG", "GIF", "APNG", ...
    pub fn type_name(&self) -> String {
        match self.format {
            ImageFormat::Jpeg => "JPG".to_owned(),
            ImageFormat::Png if self.is_animated() => "APNG".to_owned(),
            other => format!("{other:?}").to_uppercase(),
        }
    }

    /// The picture, or the first frame of an animation.
    pub fn first_frame(&self) -> Result<RgbaImage> {
        if let Some(mut frames) = self.animation()?
            && let Some(frame) = frames.next()
        {
            return Ok(frame?.into_buffer());
        }
        let mut reader = ImageReader::open(&self.path)?.with_guessed_format()?;
        reader.limits(limits());
        Ok(reader.decode()?.into_rgba8())
    }

    /// Give the frames with these (ascending) numbers to `each`, one after the other,
    /// so a long animation never has to fit into memory.
    pub fn for_frames(
        &self,
        numbers: &[usize],
        mut each: impl FnMut(RgbaImage) -> Result<()>,
    ) -> Result<()> {
        if !self.is_animated() {
            return each(self.first_frame()?);
        }
        let frames = self
            .animation()?
            .context("the file changed while it was read")?;
        let mut wanted = numbers.iter().copied().peekable();
        for (number, frame) in frames.enumerate() {
            let Some(&next) = wanted.peek() else { break };
            let frame = frame?;
            if number == next {
                wanted.next();
                each(frame.into_buffer())?;
            }
        }
        ensure!(
            wanted.peek().is_none(),
            "the file changed while it was read"
        );
        Ok(())
    }

    /// All frames, or `None` if the file can't be an animation.
    fn animation(&self) -> Result<Option<Frames<'static>>> {
        let file = BufReader::new(File::open(&self.path)?);
        Ok(match self.format {
            ImageFormat::Gif => {
                let mut decoder = GifDecoder::new(file)?;
                decoder.set_limits(limits())?;
                Some(decoder.into_frames())
            }
            ImageFormat::Png => {
                let decoder = PngDecoder::with_limits(file, limits())?;
                if decoder.is_apng()? {
                    Some(decoder.apng()?.into_frames())
                } else {
                    None
                }
            }
            ImageFormat::WebP => {
                let mut decoder = WebPDecoder::new(file)?;
                decoder.set_limits(limits())?;
                decoder.has_animation().then(|| decoder.into_frames())
            }
            _ => None,
        })
    }
}

/// Refuse absurd sizes instead of running out of memory. The defaults only limit the memory.
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits
}

fn delay_ms(frame: &image::Frame) -> u32 {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    match numerator / denominator.max(1) {
        0 => DEFAULT_DELAY,
        ms => ms,
    }
}
