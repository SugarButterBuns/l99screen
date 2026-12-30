//! Drives the window without a screen, through its accessibility tree.

use std::path::Path;
use std::thread;

use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, HarnessBuilder};

use super::*;

fn window() -> Harness<'static, App> {
    HarnessBuilder::default()
        .with_size(view::WINDOW_SIZE)
        .build_eframe(|cc| App::new(&cc.egui_ctx))
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// Draw frames until `done`, since other threads need a moment.
#[track_caller]
fn wait(window: &mut Harness<App>, done: impl Fn(&App) -> bool) {
    for _ in 0..500 {
        window.step();
        if done(window.state()) {
            window.step();
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("nothing happened, status: {}", window.state().status);
}

fn open(window: &mut Harness<App>, name: &str) {
    window.state_mut().load(data(name));
    wait(window, App::can_upload);
}

fn click(window: &mut Harness<App>, label: &str) {
    window.get_by_label(label).click();
    window.step();
    window.step();
}

fn plug_in(window: &mut Harness<App>, port: Option<&str>) {
    let ports = Ports {
        all: ["COM1"]
            .into_iter()
            .chain(port)
            .map(str::to_owned)
            .collect(),
        screen: port.map(str::to_owned),
    };
    window.state_mut().handle(Event::Ports(ports));
    window.step();
}

#[test]
fn starts_empty() {
    let mut window = window();
    window.step();
    window.get_by_label("No file chosen");
    assert!(!window.state().can_upload());
}

#[test]
fn shows_the_connection() {
    let mut window = window();
    plug_in(&mut window, None);
    window.get_by_label("Keyboard not connected");
    assert!(window.state().status.starts_with("Connect the L99"));
    plug_in(&mut window, Some("COM7"));
    window.get_by_label("Connected · COM7");
    assert_eq!(window.state().port, "COM7");
    assert!(window.state().status.starts_with("Keyboard connected"));
    // Plugged into another socket it gets another name.
    plug_in(&mut window, Some("COM8"));
    assert_eq!(window.state().port, "COM8");
    // A port chosen by hand stays.
    window.state_mut().port = "COM1".to_owned();
    plug_in(&mut window, Some("COM8"));
    assert_eq!(window.state().port, "COM1");
}

#[test]
fn animation_can_be_sent_as_picture() {
    let mut window = window();
    open(&mut window, "test_anim.gif");
    window.get_by_label("test_anim.gif");
    window.get_by_label_contains("→ Animation · 12 frames");
    window.get_by_label("Goes to the animation slot. Your picture is kept.");

    click(&mut window, "Picture");
    wait(&mut window, App::can_upload);
    window.get_by_label("→ Picture · 320 × 480 (first frame)");
    window.get_by_label("Goes to the picture slot. Your animation is kept.");
}

#[test]
fn settings_change_the_picture() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    let pixels =
        |window: &Harness<App>| window.state().preview.as_ref().unwrap().upload.frames[0].clone();
    let before = pixels(&window);
    for label in ["90°", "Fit", "180°", "Stretch"] {
        click(&mut window, label);
        wait(&mut window, App::can_upload);
    }
    assert_eq!(window.state().rotation, Rotation::Half);
    assert_eq!(window.state().fit, Fit::Stretch);
    assert!(pixels(&window) == image::imageops::rotate180(&before));
    // A still picture has no animation to send.
    click(&mut window, "Animation");
    wait(&mut window, App::can_upload);
    window.get_by_label("→ Picture · 320 × 480");
}

#[test]
fn frame_delay_applies() {
    let mut window = window();
    open(&mut window, "test_anim.gif");
    click(&mut window, "Advanced");
    window.get_by_label("0 keeps the GIF's own timing");
    window.state_mut().delay = 200;
    window.state_mut().render();
    wait(&mut window, App::can_upload);
    assert_eq!(
        window.state().preview.as_ref().unwrap().upload.delays,
        [200; 12]
    );
    window.get_by_label("→ Animation · 12 frames · 2.4 s");
}

#[test]
fn unreadable_file_keeps_the_last_one() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    window.state_mut().load(data("missing.png"));
    wait(&mut window, |app| app.dialog.is_some() && app.can_upload());
    window.get_by_label_contains("Can't open this file");
    click(&mut window, "OK");
    assert_eq!(window.state().dialog, None);
    window.get_by_label("test_pattern.png");
}

#[test]
fn newest_file_wins() {
    let mut window = window();
    for name in [
        "test_anim.gif",
        "test_pattern.png",
        "test_anim.gif",
        "test_pattern.png",
    ] {
        window.state_mut().load(data(name));
        window.step();
    }
    click(&mut window, "Fit"); // while still loading
    wait(&mut window, App::can_upload);
    window.get_by_label("test_pattern.png");
    window.get_by_label("→ Picture · 320 × 480");
}

#[test]
fn failed_upload_is_reported() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    window.state_mut().port = "NOPE99".to_owned();
    click(&mut window, "Upload to keyboard");
    wait(&mut window, |app| app.busy == Busy::No);
    // In the dialog and in the status line.
    let message = "Upload failed: couldn't open NOPE99";
    assert_eq!(window.get_all_by_label_contains(message).count(), 2);
    click(&mut window, "OK");
    assert!(window.state().can_upload());
}

#[test]
fn progress_and_success() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    window.state_mut().handle(Event::Progress(0.425));
    window.step();
    window.get_by_label("Uploading…  42%");
    assert!(!window.state().can_upload());
    window.state_mut().handle(Event::Uploaded(Ok(())));
    window.step();
    window.get_by_label("Upload to keyboard");
    window.get_by_label("Done! Your keyboard screen is updated.");
}

#[cfg(target_os = "linux")]
#[test]
fn permission_is_asked_for() {
    let mut window = window();
    let denied = Event::Uploaded(Err(Failure::NeedsAccess("/dev/ttyACM0".to_owned())));
    window.state_mut().handle(denied);
    window.step(); // measures the dialog
    window.step(); // shows it
    click(&mut window, "Not now");
    assert_eq!(window.state().dialog, None);
    window.get_by_label("Upload cancelled: permission not set up.");
}

#[test]
fn still_picture_is_never_an_animation() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    click(&mut window, "Animation");
    wait(&mut window, App::can_upload);
    window.get_by_label("Not an animation, so it goes to the picture slot.");
    window.get_by_label("→ Picture · 320 × 480");
}

#[test]
fn unprepared_file_cant_be_uploaded() {
    let mut window = window();
    open(&mut window, "test_pattern.png");
    let failed = Event::Rendered {
        number: window.state().job,
        result: Err("the file is damaged".to_owned()),
    };
    window.state_mut().handle(failed);
    window.step();
    assert!(!window.state().can_upload());
    window.get_by_label("Couldn't read the file: the file is damaged");
}

#[test]
fn port_can_be_chosen() {
    let mut window = window();
    let ports = Ports {
        screen: None,
        all: vec!["COM7".to_owned(), "COM8".to_owned()],
    };
    window.state_mut().handle(Event::Ports(ports));
    click(&mut window, "Advanced");
    click(&mut window, "Choose a port");
    window.step();
    click(&mut window, "COM8");
    assert_eq!(window.state().port, "COM8");
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        unreachable!("the app reads the file itself")
    }
}

#[test]
fn dropped_file_is_opened() {
    let mut window = window();
    let file = Dropped(data("test_anim.gif"));
    window.input_mut().dropped_files.push(Arc::new(file));
    window.step();
    window.input_mut().dropped_files.clear();
    wait(&mut window, App::can_upload);
    window.get_by_label("test_anim.gif");
}
