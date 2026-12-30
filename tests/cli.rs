//! Runs the `l99screen` program itself.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Checksums of the pixels that version 1.0-3, written in Python, made of the test files.
/// (file, --fit, --rotate, CRC-16 in the header of the stored picture)
#[rustfmt::skip]
const MADE_BY_VERSION_1: [(&str, &str, &str, u16); 24] = [
    ("test_pattern.png", "cover", "0", 0x7786),
    ("test_pattern.png", "cover", "90", 0x9e79),
    ("test_pattern.png", "cover", "180", 0x69f1),
    ("test_pattern.png", "cover", "270", 0x0e40),
    ("test_pattern.png", "contain", "0", 0x7786),
    ("test_pattern.png", "contain", "90", 0x5885),
    ("test_pattern.png", "contain", "180", 0x69f1),
    ("test_pattern.png", "contain", "270", 0x9eb9),
    ("test_pattern.png", "stretch", "0", 0x7786),
    ("test_pattern.png", "stretch", "90", 0x98e7),
    ("test_pattern.png", "stretch", "180", 0x69f1),
    ("test_pattern.png", "stretch", "270", 0xc144),
    ("test_anim.gif", "cover", "0", 0x2579),
    ("test_anim.gif", "cover", "90", 0xcdba),
    ("test_anim.gif", "cover", "180", 0xfd54),
    ("test_anim.gif", "cover", "270", 0xaec5),
    ("test_anim.gif", "contain", "0", 0x2579),
    ("test_anim.gif", "contain", "90", 0x32d1),
    ("test_anim.gif", "contain", "180", 0xfd54),
    ("test_anim.gif", "contain", "270", 0x0692),
    ("test_anim.gif", "stretch", "0", 0x2579),
    ("test_anim.gif", "stretch", "90", 0x1f50),
    ("test_anim.gif", "stretch", "180", 0xfd54),
    ("test_anim.gif", "stretch", "270", 0x24b6),
];

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn l99screen(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_l99screen"))
        .args(args)
        .output()
        .expect("the program starts")
}

fn succeeds(args: &[&str]) -> String {
    let output = l99screen(args);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {errors}");
    String::from_utf8(output.stdout).unwrap()
}

/// The flash contents in a file written by `--dump`, and the address of the first write.
fn read_dump(path: &Path) -> (u32, Vec<u8>) {
    let dump = std::fs::read(path).unwrap();
    let mut rest = dump.as_slice();
    let mut first = None;
    let mut flash = Vec::new();
    while let [0x5A, 0xA5, a, b, c, tail @ ..] = rest {
        let (message, tail) = tail.split_at(u32::from_be_bytes([0, *a, *b, *c]) as usize);
        rest = tail;
        if message[0] == 0x64 {
            first.get_or_insert(u32::from_be_bytes(message[1..5].try_into().unwrap()));
            flash.extend(&message[5..message.len() - 2]);
        }
    }
    assert!(rest.is_empty());
    (first.unwrap(), flash)
}

#[test]
fn pictures_are_the_same_as_in_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let dump = dir.path().join("dump.bin");
    for (file, fit, rotate, checksum) in MADE_BY_VERSION_1 {
        let (file, out) = (data(file), dump.to_str().unwrap());
        let file = file.to_str().unwrap();
        succeeds(&[
            "image", file, "--fit", fit, "--rotate", rotate, "--dump", out,
        ]);
        let (address, flash) = read_dump(&dump);
        assert_eq!(address, 0x041E_0000);
        assert_eq!(
            flash[9..11],
            checksum.to_le_bytes(),
            "{file} {fit} {rotate}"
        );
    }
}

#[test]
fn animation_and_previews() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let (dump, gif) = (path("dump.bin"), data("test_anim.gif"));
    let gif = gif.to_str().unwrap();

    for preview in ["preview.gif", "preview.png"] {
        let args = ["gif", gif, "--max-frames", "5", "--delay", "70"];
        let preview = path(preview);
        let out = succeeds(&[&args[..], &["--dump", &dump, "--preview", &preview]].concat());
        assert!(
            out.contains("5 frames, delays [70, 70, 70, 70, 70] ms"),
            "{out}"
        );
        let (address, flash) = read_dump(dir.path().join("dump.bin").as_path());
        assert_eq!(address, 0x0424_0000);
        assert_eq!((flash[13], flash.len()), (5, 5 * (20 + 154_128)));

        // The preview shows exactly what was stored, so storing the preview changes nothing.
        succeeds(&["gif", &preview, "--dump", &dump]);
        let (_, again) = read_dump(dir.path().join("dump.bin").as_path());
        let shown = |flash: &[u8]| -> Vec<u16> {
            let frame = &flash[100..];
            let color = |i: &u8| {
                let at = 16 + 2 * usize::from(*i);
                u16::from_le_bytes([frame[at], frame[at + 1]])
            };
            frame[528..154_128].iter().map(color).collect()
        };
        assert!(shown(&flash) == shown(&again), "{preview}");
    }

    let still = path("still.png");
    succeeds(&["image", gif, "--dump", &dump, "--preview", &still]);
    assert_eq!(image::image_dimensions(&still).unwrap(), (320, 480));
}

#[test]
fn problems_are_explained() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("not-a-picture.png");
    std::fs::write(&text, "hello").unwrap();
    let text = text.to_str().unwrap();
    let gif = data("test_anim.gif");
    let cases: [(&[&str], i32, &str); 5] = [
        (&["image", "missing.png"], 1, "can't open missing.png"),
        (&["image", text], 1, "not-a-picture.png"),
        (
            &["gif", gif.to_str().unwrap(), "--max-frames", "16"],
            2,
            "has not been tested",
        ),
        (
            &["image", gif.to_str().unwrap(), "--port", "NOPE99"],
            1,
            "couldn't open NOPE99",
        ),
        (&[], 2, "Usage"),
    ];
    for (args, code, message) in cases {
        let output = l99screen(args);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {errors}");
        assert!(errors.contains(message), "{args:?}: {errors}");
    }
}

#[test]
fn damaged_files_never_crash() {
    let dir = tempfile::tempdir().unwrap();
    let dump = dir.path().join("dump.bin");
    for (command, name) in [("image", "test_pattern.png"), ("gif", "test_anim.gif")] {
        let original = std::fs::read(data(name)).unwrap();
        for step in 1..12 {
            let mut damaged = original.clone();
            let at = original.len() * step / 12;
            if step % 2 == 0 {
                damaged.truncate(at);
            } else {
                damaged[at..]
                    .iter_mut()
                    .step_by(37)
                    .for_each(|byte| *byte ^= 0x55);
            }
            let file = dir.path().join(name);
            std::fs::write(&file, damaged).unwrap();
            let args = [
                command,
                file.to_str().unwrap(),
                "--dump",
                dump.to_str().unwrap(),
            ];
            let code = l99screen(&args).status.code();
            assert!(
                matches!(code, Some(0 | 1)),
                "{name} damaged at {at}: {code:?}"
            );
        }
    }
}

#[test]
fn udev_rule_is_complete() {
    let rule = succeeds(&["udev-rule"]);
    assert!(rule.contains(r#"SUBSYSTEM=="tty", ATTRS{idVendor}=="eeef""#));
    assert!(rule.ends_with('\n'));
}

/// Uploads through a pseudo terminal to a simulated keyboard.
#[cfg(target_os = "linux")]
#[test]
fn upload_to_a_simulated_keyboard() {
    use serialport::{SerialPort, TTYPort};
    use std::io::{Read, Write};

    let (mut keyboard, computer) = TTYPort::pair().unwrap();
    let port = computer.name().unwrap();
    drop(computer); // or the program couldn't open it: ports are opened exclusively
    keyboard
        .set_timeout(std::time::Duration::from_secs(5))
        .unwrap();

    let received = std::thread::spawn(move || {
        let mut flash: Vec<u8> = Vec::new();
        loop {
            let mut header = [0; 5];
            // The other end is closed before the program opens it and after it is done.
            match keyboard.read_exact(&mut header) {
                Ok(()) => {}
                Err(_) if flash.is_empty() => continue,
                Err(_) => return flash,
            }
            let mut message =
                vec![0; u32::from_be_bytes([0, header[2], header[3], header[4]]) as usize];
            keyboard.read_exact(&mut message).unwrap();
            let mut answer = message[..5].to_vec();
            if message[0] == 0x64 {
                flash.extend(&message[5..message.len() - 2]);
                answer.extend(b"OK");
            } else {
                answer.extend([0; 4]);
            }
            let crc = l99screen::protocol::crc16(&answer);
            let mut reply = vec![0x5A, 0xA5, answer.len() as u8 + 2];
            reply.extend(answer);
            reply.extend(crc.to_le_bytes());
            keyboard.write_all(&reply).unwrap();
        }
    });

    let file = data("test_anim.gif");
    let dir = tempfile::tempdir().unwrap();
    let dump = dir.path().join("dump.bin");
    succeeds(&[
        "gif",
        file.to_str().unwrap(),
        "--dump",
        dump.to_str().unwrap(),
    ]);
    let out = succeeds(&["gif", file.to_str().unwrap(), "--port", &port]);
    assert!(out.ends_with("done\n"), "{out}");
    assert!(received.join().unwrap() == read_dump(&dump).1);
}
