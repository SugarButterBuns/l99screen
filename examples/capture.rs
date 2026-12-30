//! Tools for USB captures of AULA's own software, which this app's protocol was learned from.
//!
//! ```text
//! cargo run --release --example capture -- <command> captures/dev19.txt
//! ```
//! - `summary`: which packets there are and which flash areas they write
//! - `verify`: check the framing, and that this app would send exactly the same bytes
//! - `extract`: save the stored picture and animation next to the capture
//! - `crc-search`: find the parameters of the packet checksum by trying them all
//!
//! The input has one packet per line, `number time endpoint data`, endpoint and data in hex:
//! ```text
//! tshark -r capture.pcapng -Y "usb.device_address == 19 && usb.capdata" -T fields \
//!     -e frame.number -e frame.time_relative -e usb.endpoint_address -e usb.capdata
//! ```
//! Captures hold your own uploads: don't publish them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;
use l99screen::encode::{H, Slot, W, animation_data, rgb888, still_data};
use l99screen::protocol::{CMD_CHECK, CMD_WRITE, Frame, ReplyParser, crc16, upload_frames};
use l99screen::quantize::Indexed;

struct Capture {
    /// Computer to keyboard, one frame per packet.
    sent: Vec<Vec<u8>>,
    /// Keyboard to computer.
    received: Vec<Vec<u8>>,
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [command, path] = args.as_slice() else {
        bail!("usage: capture <summary|verify|extract|crc-search> <file>");
    };
    let path = PathBuf::from(path);
    let capture = Capture::read(&path)?;
    match command.as_str() {
        "summary" => summary(&capture),
        "verify" => verify(&capture),
        "extract" => extract(&capture, path.parent().unwrap_or(Path::new(""))),
        "crc-search" => crc_search(&capture),
        other => bail!("unknown command {other}"),
    }
}

impl Capture {
    fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("can't read {}", path.display()))?;
        let mut capture = Self {
            sent: Vec::new(),
            received: Vec::new(),
        };
        for (i, line) in text.lines().enumerate() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [_, _, endpoint, data, ..] = fields.as_slice() else {
                continue;
            };
            let packet = (|| {
                let endpoint = u8::from_str_radix(endpoint.trim_start_matches("0x"), 16).ok()?;
                Some((endpoint, unhex(data)?))
            })();
            let (endpoint, data) = packet.with_context(|| format!("line {} is not hex", i + 1))?;
            if endpoint & 0x80 == 0 {
                capture.sent.push(data);
            } else {
                capture.received.push(data);
            }
        }
        ensure!(
            !capture.sent.is_empty(),
            "no packets to the keyboard in this file"
        );
        Ok(capture)
    }

    /// The sent packets as frames, checking start, length and checksum of each.
    fn frames(&self) -> Result<Vec<Frame>> {
        self.sent
            .iter()
            .enumerate()
            .map(|(i, packet)| {
                ensure!(packet.len() >= 12, "packet {i} is too short");
                let frame = Frame {
                    cmd: packet[5],
                    addr: u32::from_be_bytes([packet[6], packet[7], packet[8], packet[9]]),
                    payload: packet[10..packet.len() - 2].to_vec(),
                };
                ensure!(
                    frame.to_bytes() == *packet,
                    "packet {i} has a wrong length or checksum"
                );
                Ok(frame)
            })
            .collect()
    }
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.replace(':', "");
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    let digit = |c: u8| char::from(c).to_digit(16);
    rest.is_empty().then_some(())?;
    pairs
        .iter()
        .map(|&[a, b]| Some((digit(a)? << 4 | digit(b)?) as u8))
        .collect()
}

/// What was written from the start of `slot` on, without gaps.
fn stored(frames: &[Frame], slot: Slot) -> Vec<u8> {
    let writes: BTreeMap<u32, &[u8]> = frames
        .iter()
        .filter(|f| f.cmd == CMD_WRITE)
        .map(|f| (f.addr, &f.payload[..]))
        .collect();
    let mut data = Vec::new();
    while let Some(part) = writes.get(&(slot.address() + data.len() as u32)) {
        data.extend_from_slice(part);
    }
    data
}

fn still_pixels(data: &[u8]) -> Result<Vec<u16>> {
    let (header, pixels) = data
        .split_at_checked(11)
        .context("no picture in this capture")?;
    ensure!(
        crc16(pixels).to_le_bytes() == header[9..11],
        "the picture's checksum is wrong"
    );
    Ok(pixels
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&p| u16::from_le_bytes(p))
        .collect())
}

fn animation_frames(data: &[u8]) -> Result<(Vec<Indexed>, Vec<u16>)> {
    let count = usize::from(*data.get(13).context("no animation in this capture")?);
    let mut frames = Vec::new();
    let mut delays = Vec::new();
    for entry in data.as_chunks::<20>().0.iter().take(count) {
        let offset = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
        let size = (16 + 512 + W * H) as usize;
        let record = data
            .get(offset..offset + size)
            .context("the animation is cut off")?;
        let (palette, indices) = record[16..].split_at(512);
        let palette = palette
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        frames.push(Indexed {
            palette,
            indices: indices.to_vec(),
        });
        delays.push(u16::from_le_bytes([entry[16], entry[17]]));
    }
    Ok((frames, delays))
}

fn summary(capture: &Capture) -> Result<()> {
    println!(
        "{} packets sent, {} received",
        capture.sent.len(),
        capture.received.len()
    );
    let mut sizes = BTreeMap::new();
    for packet in &capture.sent {
        *sizes
            .entry((packet.get(5).copied().unwrap_or(0), packet.len()))
            .or_insert(0) += 1;
    }
    for ((cmd, len), count) in sizes {
        println!("  {count:5} x command {cmd:#04x}, {len} bytes");
    }
    println!("written areas:");
    let frames = capture.frames()?;
    let writes = frames.iter().filter(|f| f.cmd == CMD_WRITE);
    let mut areas: Vec<(u32, u32)> = Vec::new();
    for (start, end) in writes.map(|f| (f.addr, f.addr + f.payload.len() as u32)) {
        match areas.last_mut() {
            Some(area) if area.1 == start => area.1 = end,
            _ => areas.push((start, end)),
        }
    }
    for (start, end) in areas {
        println!("  {start:#010x}..{end:#010x} ({} bytes)", end - start);
    }
    println!("checksum replies (the algorithm of the value is unknown):");
    for reply in replies(capture)
        .into_iter()
        .filter(|r| r.cmd == CMD_CHECK)
        .take(5)
    {
        println!("  {:02x?}", reply.body);
    }
    Ok(())
}

fn replies(capture: &Capture) -> Vec<l99screen::protocol::Reply> {
    let mut parser = ReplyParser::default();
    capture
        .received
        .iter()
        .for_each(|packet| parser.push(packet));
    std::iter::from_fn(|| parser.pop()).collect()
}

fn verify(capture: &Capture) -> Result<()> {
    let frames = capture.frames()?;
    println!("framing: all {} sent packets are correct", frames.len());

    let writes = frames.iter().filter(|f| f.cmd == CMD_WRITE).count();
    let is_ok =
        |r: &&l99screen::protocol::Reply| r.cmd == CMD_WRITE && r.body.get(4..6) == Some(b"OK");
    let confirmed = replies(capture).iter().filter(is_ok).count();
    println!("replies: {confirmed} of {writes} writes confirmed");

    let mut same = confirmed == writes;
    for (name, slot) in [("picture", Slot::Picture), ("animation", Slot::Animation)] {
        let data = stored(&frames, slot);
        if data.is_empty() {
            println!("{name}: not in this capture");
            continue;
        }
        let ours = match slot {
            Slot::Picture => still_data(&still_pixels(&data)?),
            Slot::Animation => {
                let (frames, delays) = animation_frames(&data)?;
                animation_data(&frames, &delays)?
            }
        };
        let end = slot.address() + data.len() as u32;
        let theirs = frames
            .iter()
            .filter(|f| (slot.address()..end).contains(&f.addr));
        let identical = upload_frames(slot.address(), &ours).eq(theirs.cloned());
        println!(
            "{name}: {}",
            if identical { "IDENTICAL" } else { "DIFFERENT" }
        );
        same &= identical;
    }
    ensure!(same, "this app would not send the same bytes");
    Ok(())
}

fn extract(capture: &Capture, folder: &Path) -> Result<()> {
    let frames = capture.frames()?;
    let save = |name: String, colors: Vec<u16>| -> Result<()> {
        let bytes = colors.into_iter().flat_map(rgb888).collect();
        let picture = RgbImage::from_raw(W, H, bytes).context("unexpected picture size")?;
        let path = folder.join(name);
        picture.save(&path)?;
        println!("saved {}", path.display());
        Ok(())
    };
    let still = stored(&frames, Slot::Picture);
    if !still.is_empty() {
        save("still.png".to_owned(), still_pixels(&still)?)?;
    }
    let animation = stored(&frames, Slot::Animation);
    if !animation.is_empty() {
        let (frames, delays) = animation_frames(&animation)?;
        for (i, frame) in frames.iter().enumerate() {
            let colors = frame
                .indices
                .iter()
                .map(|&c| frame.palette[usize::from(c)])
                .collect();
            save(format!("animation-{i:02}.png"), colors)?;
        }
        println!("delays in ms: {delays:?}");
    }
    Ok(())
}

/// Find polynomial, start value, bit order and first byte of the 16-bit checksum.
///
/// For two messages of the same length, the checksums' difference does not depend on the start
/// value. So the polynomial can be found first and the start value afterwards.
fn crc_search(capture: &Capture) -> Result<()> {
    let queries: Vec<&[u8]> = capture
        .sent
        .iter()
        .filter(|p| p.len() == 16)
        .map(Vec::as_slice)
        .collect();
    let [a, b, c, ..] = queries.as_slice() else {
        bail!("needs three 16-byte packets")
    };
    let mut found = 0;
    for start in [0, 2, 5] {
        for reflected in [true, false] {
            for little in [true, false] {
                let sum = |p: &[u8]| {
                    let bytes = [p[14], p[15]];
                    if little {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    }
                };
                let crc =
                    |data: &[u8], poly, init| crc_with(&data[start..14], poly, init, reflected);
                let difference: Vec<u8> = a.iter().zip(*b).map(|(x, y)| x ^ y).collect();
                for poly in 1..=u16::MAX {
                    if crc(&difference, poly, 0) != sum(a) ^ sum(b) {
                        continue;
                    }
                    let fits =
                        |init: &u16| crc(a, poly, *init) == sum(a) && crc(c, poly, *init) == sum(c);
                    if let Some(init) = (0..=u16::MAX).find(fits) {
                        found += 1;
                        println!(
                            "polynomial {poly:#06x}, start value {init:#06x}, {} bits, {} result, \
                             from byte {start}",
                            if reflected { "reflected" } else { "normal" },
                            if little {
                                "little-endian"
                            } else {
                                "big-endian"
                            },
                        );
                    }
                }
            }
        }
    }
    ensure!(found > 0, "nothing fits");
    Ok(())
}

/// `poly` and `init` are written the normal way round, also for the reflected kind.
fn crc_with(data: &[u8], poly: u16, init: u16, reflected: bool) -> u16 {
    let mut crc = init;
    for &byte in data {
        let byte = if reflected { byte.reverse_bits() } else { byte };
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                crc << 1 ^ poly
            } else {
                crc << 1
            };
        }
    }
    if reflected { crc.reverse_bits() } else { crc }
}
