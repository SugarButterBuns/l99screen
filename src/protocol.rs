//! Wire protocol of the AULA L99 screen.
//!
//! The screen is a separate USB CDC-ACM serial device inside the keyboard, see [`crate::device`].
//!
//! Host to device:
//! ```text
//! 5A A5 | LEN (3 bytes, big-endian, = bytes after this field) | CMD | ADDR (4, BE)
//!       | PAYLOAD | CRC-16/MODBUS (CMD..PAYLOAD), little-endian
//! ```
//! Device to host (one USB read can hold several):
//! ```text
//! 5A A5 | LEN (1 byte) | CMD ... | CRC-16/MODBUS over the bytes after LEN, little-endian
//! ```
//! Commands seen in captures of AULA's Windows software:
//! - `0x64` writes up to 2048 bytes of flash at ADDR. Reply: ADDR + `OK`.
//! - `0x66` asks for a checksum of LEN (4-byte BE payload) bytes at ADDR, after every 128 KiB
//!   (or the final shorter part). Reply: ADDR + a 4-byte value whose algorithm is unknown.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

pub const CMD_WRITE: u8 = 0x64;
pub const CMD_CHECK: u8 = 0x66;

/// Flash bytes per write frame.
pub const CHUNK: usize = 2048;
/// Writes are followed by a checksum query every 128 KiB.
pub const GROUP: usize = 0x2_0000;

const START: [u8; 2] = [0x5A, 0xA5];

/// How long the keyboard may take to answer one frame.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "AULA L99 screen not found (USB EEEF:268A). Is the keyboard connected by USB cable \
         (not the 2.4 GHz dongle or Bluetooth)?"
    )]
    NotFound,
    #[error(
        "No permission to open {port}. Run 'l99screen setup' once (asks for your password) \
         to allow access."
    )]
    PermissionDenied { port: String },
    #[error(
        "{port} is in use by another program. Close AULA's software or any other L99 Screen \
         window, then try again."
    )]
    Busy { port: String },
    #[error("couldn't open {port}: {reason}")]
    Open { port: String, reason: String },
    #[error("no reply to command {cmd:#04x} at {addr:#010x}")]
    NoReply { cmd: u8, addr: u32 },
    #[error("write at {addr:#010x} rejected: {reply:02x?}")]
    Rejected { addr: u32, reply: Vec<u8> },
    #[error("lost the connection to the keyboard: {0}")]
    Io(#[from] io::Error),
}

/// CRC-16/MODBUS, one table lookup per byte.
pub fn crc16(data: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u16;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xA001
                } else {
                    crc >> 1
                };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    data.iter().fold(0xFFFF, |crc, &byte| {
        (crc >> 8) ^ TABLE[usize::from(crc as u8 ^ byte)]
    })
}

/// One host-to-device message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub cmd: u8,
    pub addr: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn to_bytes(&self) -> Vec<u8> {
        // CMD + ADDR + PAYLOAD + CRC. A payload is at most CHUNK bytes, so 3 bytes are plenty.
        let len = (1 + 4 + self.payload.len() + 2) as u32;
        let mut out = Vec::with_capacity(5 + len as usize);
        out.extend(START);
        out.extend(&len.to_be_bytes()[1..]);
        out.push(self.cmd);
        out.extend(self.addr.to_be_bytes());
        out.extend(&self.payload);
        let crc = crc16(&out[5..]);
        out.extend(crc.to_le_bytes());
        out
    }
}

/// The exact sequence of frames the official software sends to store `data` at `base`.
pub fn upload_frames(base: u32, data: &[u8]) -> impl Iterator<Item = Frame> {
    (base..)
        .step_by(GROUP)
        .zip(data.chunks(GROUP))
        .flat_map(|(group_addr, group)| {
            let writes = (group_addr..).step_by(CHUNK).zip(group.chunks(CHUNK));
            let writes = writes.map(|(addr, chunk)| Frame {
                cmd: CMD_WRITE,
                addr,
                payload: chunk.to_vec(),
            });
            writes.chain([Frame {
                cmd: CMD_CHECK,
                addr: group_addr,
                payload: (group.len() as u32).to_be_bytes().to_vec(),
            }])
        })
}

/// How many frames [`upload_frames`] yields for `len` bytes.
pub fn frame_count(len: usize) -> usize {
    // GROUP is a multiple of CHUNK, so groups never cut a chunk short.
    len.div_ceil(CHUNK) + len.div_ceil(GROUP)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub cmd: u8,
    /// The bytes between CMD and the CRC.
    pub body: Vec<u8>,
}

/// Cuts the incoming byte stream into replies.
#[derive(Debug, Default)]
pub struct ReplyParser {
    buf: Vec<u8>,
}

impl ReplyParser {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete, undamaged reply. Garbage and damaged replies are skipped.
    pub fn pop(&mut self) -> Option<Reply> {
        loop {
            let start = self.buf.windows(2).position(|w| w == START);
            let Some(start) = start else {
                // Keep a last 0x5A: its 0xA5 may still be on the way.
                let keep = usize::from(self.buf.last() == Some(&START[0]));
                self.buf.drain(..self.buf.len() - keep);
                return None;
            };
            self.buf.drain(..start);
            let end = 3 + usize::from(*self.buf.get(2)?);
            if self.buf.len() < end {
                return None;
            }
            let message: Vec<u8> = self.buf.drain(..end).skip(3).collect();
            if let Some((content, crc)) = message.split_last_chunk::<2>()
                && let Some((&cmd, body)) = content.split_first()
                && crc16(content) == u16::from_le_bytes(*crc)
            {
                return Some(Reply {
                    cmd,
                    body: body.to_vec(),
                });
            }
        }
    }
}

/// An open connection to the screen. Generic over the port, so tests can use a fake keyboard.
pub struct Screen<P> {
    port: P,
    parser: ReplyParser,
    timeout: Duration,
}

impl<P: Read + Write> Screen<P> {
    pub fn new(port: P, timeout: Duration) -> Self {
        Self {
            port,
            parser: ReplyParser::default(),
            timeout,
        }
    }

    /// Store `data` at flash address `base`, waiting for the reply to every frame.
    /// `progress` gets the number of frames done and the total.
    pub fn upload(
        &mut self,
        base: u32,
        data: &[u8],
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(), Error> {
        let total = frame_count(data.len());
        for (i, frame) in upload_frames(base, data).enumerate() {
            self.send(&frame)?;
            progress(i + 1, total);
        }
        Ok(())
    }

    fn send(&mut self, frame: &Frame) -> Result<(), Error> {
        self.port.write_all(&frame.to_bytes())?;
        let result = self.wait_for(frame.cmd, frame.addr)?;
        if frame.cmd == CMD_WRITE && !result.starts_with(b"OK") {
            return Err(Error::Rejected {
                addr: frame.addr,
                reply: result,
            });
        }
        Ok(())
    }

    /// Wait for the reply to `cmd` at `addr` and return what follows the address in it.
    fn wait_for(&mut self, cmd: u8, addr: u32) -> Result<Vec<u8>, Error> {
        let deadline = Instant::now() + self.timeout;
        let mut buf = [0; 256];
        loop {
            while let Some(reply) = self.parser.pop() {
                if reply.cmd == cmd
                    && let Some(rest) = reply.body.strip_prefix(&addr.to_be_bytes())
                {
                    return Ok(rest.to_vec());
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::NoReply { cmd, addr });
            }
            match self.port.read(&mut buf) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
                Ok(n) => self.parser.push(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::VecDeque;

    fn reply(content: &[u8]) -> Vec<u8> {
        let mut out = vec![0x5A, 0xA5, content.len() as u8 + 2];
        out.extend(content);
        out.extend(crc16(content).to_le_bytes());
        out
    }

    /// A keyboard that keeps what it is sent in `flash` and answers a few bytes at a time.
    #[derive(Default)]
    struct FakeKeyboard {
        flash: Vec<u8>,
        checks: Vec<(u32, u32)>,
        outgoing: VecDeque<u8>,
        base: u32,
        answer_writes_with: Option<&'static [u8]>,
    }

    impl Write for FakeKeyboard {
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            assert_eq!(frame[..2], START);
            assert_eq!(
                u32::from_be_bytes([0, frame[2], frame[3], frame[4]]) as usize,
                frame.len() - 5
            );
            let (content, crc) = frame[5..].split_last_chunk::<2>().unwrap();
            assert_eq!(crc16(content), u16::from_le_bytes(*crc));
            let addr = u32::from_be_bytes(content[1..5].try_into().unwrap());
            let payload = &content[5..];
            let mut answer = content[..5].to_vec();
            match content[0] {
                CMD_WRITE => {
                    assert!(payload.len() <= CHUNK);
                    assert_eq!(addr - self.base, self.flash.len() as u32);
                    self.flash.extend(payload);
                    answer.extend(self.answer_writes_with.unwrap_or(b"OK"));
                }
                CMD_CHECK => {
                    self.checks
                        .push((addr, u32::from_be_bytes(payload.try_into().unwrap())));
                    answer.extend([1, 2, 3, 4]);
                }
                other => panic!("unknown command {other:#x}"),
            }
            self.outgoing.extend([0x5A, 0x00]); // line noise before the reply
            self.outgoing.extend(reply(&answer));
            Ok(frame.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Read for FakeKeyboard {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.outgoing.is_empty() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let n = self.outgoing.len().min(3);
            self.outgoing.read(&mut buf[..n])
        }
    }

    #[test]
    fn crc_matches_the_published_check_value() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
    }

    #[test]
    fn frame_bytes() {
        let frame = Frame {
            cmd: CMD_CHECK,
            addr: 0x041E_0000,
            payload: vec![0, 2, 0, 0],
        };
        let bytes = frame.to_bytes();
        assert_eq!(
            bytes[..14],
            [0x5A, 0xA5, 0, 0, 11, 0x66, 0x04, 0x1E, 0, 0, 0, 2, 0, 0]
        );
        assert_eq!(bytes[14..], crc16(&bytes[5..14]).to_le_bytes());
    }

    #[test]
    fn upload_stores_everything_and_checks_every_group() {
        let base = 0x0424_0000;
        let data: Vec<u8> = (0..GROUP * 2 + CHUNK + 7)
            .map(|i| ((i * 31) >> 3) as u8)
            .collect();
        let mut screen = Screen::new(
            FakeKeyboard {
                base,
                ..Default::default()
            },
            Duration::from_secs(1),
        );
        let mut seen = Vec::new();
        screen
            .upload(base, &data, |done, total| seen.push((done, total)))
            .unwrap();
        assert!(screen.port.flash == data);
        let group = GROUP as u32;
        assert_eq!(
            screen.port.checks,
            [
                (base, group),
                (base + group, group),
                (base + 2 * group, CHUNK as u32 + 7)
            ]
        );
        assert_eq!(seen.last(), Some(&(seen.len(), seen.len())));
    }

    #[test]
    fn refused_write_and_silence_are_errors() {
        let keyboard = FakeKeyboard {
            answer_writes_with: Some(b"NO"),
            ..Default::default()
        };
        let error = Screen::new(keyboard, Duration::from_secs(1)).upload(0, &[1], |_, _| {});
        assert!(
            matches!(error, Err(Error::Rejected { addr: 0, .. })),
            "{error:?}"
        );

        struct Silent;
        impl Read for Silent {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::TimedOut.into())
            }
        }
        impl Write for Silent {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let error = Screen::new(Silent, Duration::from_millis(20)).upload(0, &[1], |_, _| {});
        assert!(
            matches!(
                error,
                Err(Error::NoReply {
                    cmd: CMD_WRITE,
                    addr: 0
                })
            ),
            "{error:?}"
        );
    }

    #[test]
    fn damaged_reply_is_skipped() {
        let mut parser = ReplyParser::default();
        let mut damaged = reply(b"\x64abcdOK");
        damaged[5] ^= 1;
        parser.push(&damaged);
        parser.push(&reply(b"\x66abcd"));
        assert_eq!(
            parser.pop(),
            Some(Reply {
                cmd: 0x66,
                body: b"abcd".to_vec()
            })
        );
        assert_eq!(parser.pop(), None);
    }

    proptest! {
        #[test]
        fn parser_never_panics(chunks: Vec<Vec<u8>>) {
            let mut parser = ReplyParser::default();
            for chunk in chunks {
                parser.push(&chunk);
                while parser.pop().is_some() {}
            }
        }

        #[test]
        fn replies_survive_any_split(cut in 0usize..12, body in prop::collection::vec(any::<u8>(), 5)) {
            let bytes = reply(&[&[0x64], &body[..]].concat());
            let cut = cut.min(bytes.len());
            let mut parser = ReplyParser::default();
            parser.push(&bytes[..cut]);
            let early = parser.pop();
            parser.push(&bytes[cut..]);
            prop_assert_eq!(early.or_else(|| parser.pop()), Some(Reply { cmd: 0x64, body }));
        }

        #[test]
        fn frame_count_is_right(len in 1usize..GROUP * 3) {
            prop_assert_eq!(upload_frames(0, &vec![0; len]).count(), frame_count(len));
        }
    }
}
