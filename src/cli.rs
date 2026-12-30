//! The `l99screen` command line.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, CommandFactory, Parser, Subcommand};
use image::RgbImage;

use crate::device::{self, Port, Ports};
use crate::encode::{Fit, H, MAX_FRAMES, Rotation, Upload, W};
use crate::linux_access;
use crate::protocol::{Error, Screen, upload_frames};
use crate::source::Source;

/// Set the picture or animation on the AULA L99 keyboard screen.
#[derive(Debug, Parser)]
#[command(name = "l99screen", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Set a still picture (JPG, PNG, ...)
    Image(Common),
    /// Set an animation (GIF, APNG, WebP)
    Gif {
        #[command(flatten)]
        common: Common,
        /// Frames kept, picked evenly. 15 is the tested maximum
        #[arg(long, value_name = "N", default_value_t = MAX_FRAMES as u8,
              value_parser = clap::value_parser!(u8).range(1..))]
        max_frames: u8,
        /// Milliseconds per frame, instead of the file's own timing
        #[arg(long, value_name = "MS")]
        delay: Option<u32>,
        #[arg(long, hide = true)]
        i_know_the_risk: bool,
    },
    /// Check that the keyboard's screen is connected
    Detect,
    /// Linux: allow your user to use the screen (one-time, asks for your password)
    Setup,
    /// Print the Linux udev rule
    ///
    /// Pipe it to: sudo tee /etc/udev/rules.d/70-aula-l99-screen.rules
    UdevRule,
    /// Open the window
    Gui { file: Option<PathBuf> },
}

#[derive(Debug, Args)]
struct Common {
    file: PathBuf,
    #[arg(long, value_enum, default_value_t)]
    fit: Fit,
    /// Rotate clockwise before fitting (for landscape pictures, try 90)
    #[arg(long, value_enum, default_value_t, value_name = "DEGREES")]
    rotate: Rotation,
    /// Serial port [default: find the keyboard]
    #[arg(long)]
    port: Option<String>,
    /// Also save what the screen will show
    #[arg(long, value_name = "OUT")]
    preview: Option<PathBuf>,
    /// Write the USB data to a file instead of sending it (for testing)
    #[arg(long, value_name = "OUT")]
    dump: Option<PathBuf>,
}

/// Whether `arg`, given as first argument, belongs to the command line rather than being a file
/// for the window.
pub fn handles(arg: &OsStr) -> bool {
    let is_option = arg.as_encoded_bytes().starts_with(b"-");
    is_option
        || Cli::command()
            .get_subcommands()
            .any(|c| arg == c.get_name())
}

pub fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {}", crate::describe(&e));
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<ExitCode> {
    match command {
        Command::Image(common) => {
            let upload = Upload::still(&open_source(&common.file)?, common.fit, common.rotate)?;
            deliver(&common, &upload)?;
        }
        Command::Gif {
            max_frames,
            i_know_the_risk: false,
            ..
        } if usize::from(max_frames) > MAX_FRAMES => {
            eprintln!(
                "--max-frames above {MAX_FRAMES} has not been tested and could overwrite other \
                 data in the keyboard's flash. Add --i-know-the-risk to allow it."
            );
            return Ok(ExitCode::from(2));
        }
        Command::Gif {
            common,
            max_frames,
            delay,
            ..
        } => {
            let source = open_source(&common.file)?;
            let delay = delay.filter(|&ms| ms > 0);
            let upload =
                Upload::animation(&source, common.fit, common.rotate, max_frames.into(), delay)?;
            println!(
                "{} frames, delays {:?} ms",
                upload.frames.len(),
                upload.delays
            );
            deliver(&common, &upload)?;
        }
        Command::Detect => match Ports::scan().screen {
            Some(port) => println!("AULA L99 screen found at {port}"),
            None => bail!("not found: connect the keyboard with a USB cable"),
        },
        Command::Setup if !linux_access::is_linux() => {
            println!("Nothing to set up on this system.");
        }
        Command::Setup => {
            let message = linux_access::install_rule(io::stdin().is_terminal());
            println!("{}", message.map_err(|e| anyhow!(e))?);
        }
        Command::UdevRule => print!("{}", linux_access::RULE),
        Command::Gui { file } => crate::gui::run(file)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn open_source(path: &Path) -> Result<Source> {
    Source::open(path).with_context(|| format!("can't open {}", path.display()))
}

fn deliver(options: &Common, upload: &Upload) -> Result<()> {
    if let Some(path) = &options.preview {
        save_preview(path, upload)
            .with_context(|| format!("can't save the preview to {}", path.display()))?;
        println!("preview saved to {}", path.display());
    }

    let base = upload.slot.address();
    if let Some(path) = &options.dump {
        let mut file = BufWriter::new(File::create(path)?);
        for frame in upload_frames(base, &upload.data) {
            file.write_all(&frame.to_bytes())?;
        }
        file.flush()?;
        println!(
            "wrote {} bytes as raw frames to {} (nothing sent)",
            upload.data.len(),
            path.display()
        );
        return Ok(());
    }

    let port = device::resolve(options.port.as_deref())?;
    let mut screen = open_screen(&port)?;
    println!("using {port}");
    let start = Instant::now();
    screen.upload(base, &upload.data, |done, total| {
        let percent = done * 100 / total;
        eprint!(
            "\ruploading [{:<25}] {percent:3}%  {:4.1}s",
            "#".repeat(percent / 4),
            start.elapsed().as_secs_f32()
        );
        if done == total {
            eprintln!();
        }
    })?;
    println!("done");
    Ok(())
}

/// Open the screen. On Linux, offer the one-time permission setup if access is denied.
fn open_screen(port: &str) -> Result<Screen<Port>> {
    match device::open(port) {
        Err(denied @ Error::PermissionDenied { .. })
            if linux_access::is_linux() && io::stdin().is_terminal() =>
        {
            print!(
                "{port} needs a one-time permission setup (asks for your password). \
                 Do it now? [Y/n] "
            );
            io::stdout().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            if !matches!(answer.trim().to_lowercase().as_str(), "" | "y" | "yes") {
                return Err(denied.into());
            }
            println!(
                "{}",
                linux_access::install_rule(true).map_err(|e| anyhow!(e))?
            );
            linux_access::wait_for_access(port).map_err(|e| anyhow!(e))?;
            Ok(device::open(port)?)
        }
        result => Ok(result?),
    }
}

/// Save what the screen will show. Animations need a .gif or .png/.apng file.
fn save_preview(path: &Path, upload: &Upload) -> Result<()> {
    let [first, rest @ ..] = upload.frames.as_slice() else {
        bail!("there are no frames")
    };
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    match extension.as_str() {
        _ if rest.is_empty() => first.save(path)?,
        "gif" => save_gif(path, upload)?,
        "png" | "apng" => save_apng(path, upload)?,
        _ => bail!("an animation can be saved as .gif or .png"),
    }
    Ok(())
}

fn save_gif(path: &Path, upload: &Upload) -> Result<()> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = gif::Encoder::new(file, W as u16, H as u16, &[])?;
    encoder.set_repeat(gif::Repeat::Infinite)?;
    for (frame, &delay) in upload.frames.iter().zip(&upload.delays) {
        // At most 256 colours each, so the encoder keeps them exactly.
        let mut frame = gif::Frame::from_rgb(W as u16, H as u16, frame.as_raw());
        frame.delay = (delay + 5) / 10; // GIF counts in 10 ms steps
        encoder.write_frame(&frame)?;
    }
    Ok(())
}

fn save_apng(path: &Path, upload: &Upload) -> Result<()> {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(path)?), W, H);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_animated(upload.frames.len() as u32, 0)?;
    let mut writer = encoder.write_header()?;
    for (frame, &delay) in upload.frames.iter().zip(&upload.delays) {
        writer.set_frame_delay(delay, 1000)?;
        writer.write_image_data(RgbImage::as_raw(frame))?;
    }
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn too_many_frames_need_consent() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["l99screen"], args].concat());
        assert!(parse(&["gif", "a.gif", "--max-frames", "0"]).is_err());
        assert!(parse(&["gif", "a.gif", "--max-frames", "256"]).is_err());
        assert!(parse(&["image", "a.png", "--rotate", "45"]).is_err());
        let cli = parse(&["gif", "missing.gif", "--max-frames", "16"]).unwrap();
        assert_eq!(run(cli.command).unwrap(), ExitCode::from(2));
    }
}
