# l99screen

Set the picture or GIF on the **AULA L99** keyboard's 320×480 screen from Linux (also works on Windows).
Unofficial; protocol reverse-engineered from USB captures of AULA's Windows software.

![L99 Screen app](docs/screenshot.png)

What's new: see [CHANGELOG.md](CHANGELOG.md).

## AppImage (easiest)

Download `L99_Screen-*-x86_64.AppImage` from Releases, then:

```bash
chmod +x L99_Screen-*-x86_64.AppImage
./L99_Screen-*-x86_64.AppImage            # GUI
./L99_Screen-*-x86_64.AppImage gif a.gif  # command line works too
```

**Permissions are handled for you.** Linux doesn't let normal users open the keyboard's serial port
by default. The first time an upload is refused, the app offers to fix it: your system asks for your
password once, the app installs `/etc/udev/rules.d/70-aula-l99-screen.rules`, and the upload continues.
It won't ask again. You can also do it up front with `l99screen setup`, or by hand with
`l99screen udev-rule | sudo tee /etc/udev/rules.d/70-aula-l99-screen.rules`.

## Windows

Download `L99_Screen-*-windows.exe` from Releases and run it. It's a single file with nothing
to install, and it doesn't need AULA's software. The exe isn't code-signed, so SmartScreen may warn
the first time: click **More info → Run anyway**.

## Build from source

L99 Screen is written in Rust. Install Rust from [rustup.rs](https://rustup.rs) (1.95 or newer), then
run this in the project folder:

```bash
cargo install --locked --path .
```

This gives you two programs: `l99screen` (command line) and `l99screen-gui` (window). On Linux you also
need a C compiler for linking (`build-essential`, `gcc` or `base-devel`); no other packages are needed
to build. The window uses the graphics and keyboard libraries every desktop has (OpenGL, X11 or
Wayland, xkbcommon).

To build the same file that's in Releases, run `cargo xtask dist`. It puts the Windows exe or the Linux
AppImage in `dist/`. On Windows it needs the `stable-x86_64-pc-windows-msvc` toolchain and Microsoft's
C++ Build Tools; on Linux it downloads `appimagetool`.

Connect the keyboard **with the USB cable** (uploads don't work over the 2.4 GHz dongle or Bluetooth).

### GUI

```bash
l99screen-gui
```

Drop a picture or GIF on the preview (or click it to pick one), choose how it fits, then **Upload to keyboard**.
The preview shows exactly what the screen will show, including the GIF timing.

### Command line

```bash
l99screen detect
l99screen image picture.jpg
l99screen gif animation.gif
```

Options: `--fit cover|contain|stretch`, `--rotate 90`, `--preview out.png` (save what will be shown),
`--port /dev/ttyACM0`, and for GIFs `--max-frames N` (default and tested limit 15) and `--delay MS`.

## How it works

The screen is a separate USB serial device in the keyboard (`EEEF:268A`, `/dev/ttyACM*`, 115200 baud).
Frames are `5A A5 | len(3, BE) | cmd | addr(4, BE) | payload | CRC-16/MODBUS (LE)`.
Command `0x64` writes 2 KiB of flash; `0x66` asks for a checksum after every 128 KiB.

| What | Flash address | Format |
|---|---|---|
| Still image | `0x041E0000` | 11-byte header + 320×480 RGB565 little-endian |
| Animation | `0x04240000` | 20-byte entry per frame, then per frame: 16-byte `LT` header, 256-colour RGB565 palette, 320×480 indices |

See `src/protocol.rs` and `src/encode.rs` for field-level detail. `examples/capture.rs` has tools for
USB captures of the official software; `verify` checks that this app would send exactly the same bytes:

```bash
cargo run --release --example capture -- verify captures/dev19.txt
```

| Where | What |
|---|---|
| `src/source.rs` | Opens the picture or animation |
| `src/resample.rs`, `src/quantize.rs` | Scaling, and reducing an animation to 256 colours |
| `src/encode.rs`, `src/protocol.rs` | The bytes the keyboard stores, and how they're sent |
| `src/device.rs`, `src/linux_access.rs` | Finding and opening the port, and the Linux permission |
| `src/gui/`, `src/cli.rs` | The window and the command line |
| `xtask/` | Builds the release files |

Run the tests with `cargo test --workspace`. They don't need a keyboard: on Linux, one test uploads to a
simulated one.

## Caveats

- The animation is limited to 15 frames by default, the same as the official software. More frames
  would write further into flash, which hasn't been tested and may overwrite other data.
- The `0x66` checksum value returned by the keyboard isn't verified yet (algorithm unknown), but
  each 2 KiB write is acknowledged with `OK`.
- ModemManager can grab new `/dev/ttyACM*` devices. The udev rule tells it to ignore this one.

## Privacy

L99 Screen is fully local and works offline. It has no network code at all.

**What it does:**
- Reads the picture or GIF you choose.
- Sends it to the keyboard over USB, using the keyboard screen's serial port.
- Lists USB serial ports every 2 seconds while it's open, to show whether the keyboard is connected.
- On Linux only, and only if you agree, installs one file for access permission:
  `/etc/udev/rules.d/70-aula-l99-screen.rules`. This is the one time it asks for your password.

**What it doesn't do:**
- No internet connections, update checks, crash reports, telemetry or usage stats.
- No accounts or sign-in.
- No settings files, logs or history. Closing the app leaves nothing behind.
- No reading of your files other than the one you pick. (It also reads your system's fonts, to draw
  text the way your desktop does.)
- It doesn't need or contact AULA's software.

It's built on open-source Rust libraries that work offline: image, gif and png (pictures),
serialport (USB serial), and egui with rfd (window and file picker). They're compiled into the
program. Downloads happen only when the app is built, never when it runs.

To check for yourself, read the source in `src/`, or block the app in your firewall or turn
off your network: it works the same.

## License

[MIT](LICENSE). This is an independent project, not affiliated with or endorsed by AULA. "AULA"
and "L99" are used only to name the hardware it works with.
