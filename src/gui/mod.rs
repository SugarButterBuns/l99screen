//! The window: drop a picture or GIF, see it on a mock screen, upload it.
//!
//! This file holds the state and what happens to it. [`view`] draws it, [`worker`] does the slow
//! work on other threads and reports back with [`Event`]s, [`theme`] has colours and fonts.

mod theme;
mod view;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{self, Color32, ColorImage, TextureFilter, TextureHandle, TextureOptions, vec2};

use crate::device::Ports;
use crate::encode::{Fit, H, Rotation, Slot, Upload, W};
use crate::linux_access;
use crate::source::Source;
use worker::{Event, Failure, Job};

const ICON: &[u8] = include_bytes!("../../packaging/linux/l99screen.png");

/// Open the window, optionally with a file, and return when it is closed.
pub fn run(file: Option<PathBuf>) -> Result<()> {
    let mut options = native_options();
    options.viewport = egui::ViewportBuilder::default()
        .with_title("L99 Screen")
        .with_app_id("l99screen")
        .with_icon(eframe::icon_data::from_png_bytes(ICON)?)
        .with_inner_size(view::WINDOW_SIZE)
        .with_min_inner_size(view::MIN_WINDOW_SIZE);
    eframe::run_native(
        "L99 Screen",
        options,
        Box::new(|cc| {
            let mut app = App::new(&cc.egui_ctx);
            worker::watch_ports(app.reporter());
            if let Some(file) = file {
                app.load(file);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}

fn native_options() -> eframe::NativeOptions {
    #[allow(unused_mut, reason = "only changed on Linux")]
    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    // The window library can't receive dropped files on Wayland. Through X11, which every Wayland
    // desktop offers to older programs, it can.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()) {
        use winit::platform::x11::EventLoopBuilderExtX11;
        options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_x11();
        }));
    }
    options
}

/// The "Send to" choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Automatic,
    Picture,
    Animation,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Busy {
    No,
    /// Part done, 0 to 1.
    Uploading(f32),
    /// Installing the Linux permission.
    SettingUpAccess,
}

/// A question or message in front of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Dialog {
    Error(String),
    /// Offer to install the Linux permission for this port.
    AskAccess(String),
}

struct Preview {
    upload: Arc<Upload>,
    textures: Vec<TextureHandle>,
    started: Instant,
}

impl Preview {
    /// The frame to show now, and how long until the next one.
    fn current(&self) -> (&TextureHandle, Option<Duration>) {
        let total = self.upload.total_ms();
        if self.textures.len() < 2 || total == 0 {
            return (&self.textures[0], None);
        }
        let mut left = (self.started.elapsed().as_millis() % u128::from(total)) as u32;
        for (texture, &delay) in self.textures.iter().zip(&self.upload.delays) {
            let delay = u32::from(delay);
            if left < delay {
                return (texture, Some(Duration::from_millis((delay - left).into())));
            }
            left -= delay;
        }
        (&self.textures[0], None) // not reached: `left` is below the sum of all delays
    }
}

pub struct App {
    ctx: egui::Context,
    events: Receiver<Event>,
    event_sender: Sender<Event>,
    jobs: Sender<Job>,

    source: Option<Arc<Source>>,
    preview: Option<Preview>,
    /// Number of the newest job. Results of older ones are ignored.
    job: u64,
    loading: bool,
    rendering: bool,
    choosing_file: bool,
    busy: Busy,
    ports: Option<Ports>,

    fit: Fit,
    rotation: Rotation,
    target: Target,
    /// Milliseconds per frame, 0 for the file's own timing.
    delay: u32,
    port: String,
    advanced: bool,

    status: String,
    status_color: Color32,
    dialog: Option<Dialog>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        theme::apply(ctx);
        let (event_sender, events) = mpsc::channel();
        let reporter = worker::Reporter::new(event_sender.clone(), ctx.clone());
        Self {
            ctx: ctx.clone(),
            events,
            event_sender,
            jobs: worker::start_renderer(reporter),
            source: None,
            preview: None,
            job: 0,
            loading: false,
            rendering: false,
            choosing_file: false,
            busy: Busy::No,
            ports: None,
            fit: Fit::Cover,
            rotation: Rotation::None,
            target: Target::Automatic,
            delay: 0,
            port: String::new(),
            advanced: false,
            status: "Drop a picture or GIF to get started.".to_owned(),
            status_color: theme::FAINT,
            dialog: None,
        }
    }

    fn reporter(&self) -> worker::Reporter {
        worker::Reporter::new(self.event_sender.clone(), self.ctx.clone())
    }

    fn say(&mut self, text: impl Into<String>, color: Color32) {
        self.status = text.into();
        self.status_color = color;
    }

    fn connected_port(&self) -> Option<&str> {
        self.ports.as_ref()?.screen.as_deref()
    }

    fn can_upload(&self) -> bool {
        self.preview.is_some() && self.busy == Busy::No && !self.rendering && !self.loading
    }

    // ---- actions ---------------------------------------------------------------------------

    fn choose_file(&mut self) {
        if !self.choosing_file && self.busy == Busy::No {
            self.choosing_file = true;
            worker::choose_file(self.reporter());
        }
    }

    fn load(&mut self, path: PathBuf) {
        self.job += 1;
        self.loading = true;
        self.say("Opening the file…", theme::MUTED);
        self.send_job(Job::Open {
            number: self.job,
            path,
        });
    }

    /// Prepare the current file again, after a setting changed.
    fn render(&mut self) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if self.loading {
            return; // happens anyway once the new file is open
        }
        self.job += 1;
        self.rendering = true;
        self.say("Preparing preview…", theme::MUTED);
        let slot = match self.target {
            _ if !source.is_animated() => Slot::Picture,
            Target::Picture => Slot::Picture,
            Target::Automatic | Target::Animation => Slot::Animation,
        };
        self.send_job(Job::Render {
            number: self.job,
            source,
            fit: self.fit,
            rotation: self.rotation,
            slot,
            delay: (self.delay > 0).then_some(self.delay),
        });
    }

    fn send_job(&self, job: Job) {
        // The renderer runs as long as `self.jobs` exists.
        let _ = self.jobs.send(job);
    }

    fn upload(&mut self) {
        if !self.can_upload() {
            return;
        }
        let Some(preview) = &self.preview else { return };
        let port = Some(self.port.trim()).filter(|port| !port.is_empty());
        worker::upload(
            self.reporter(),
            port.map(str::to_owned),
            preview.upload.clone(),
        );
        self.busy = Busy::Uploading(0.0);
        self.say("Uploading to the keyboard…", theme::ACCENT);
    }

    fn set_up_access(&mut self, port: String) {
        self.busy = Busy::SettingUpAccess;
        self.say("Waiting for your password…", theme::ACCENT);
        worker::set_up_access(self.reporter(), port);
    }

    fn fail(&mut self, message: String) {
        self.say(message.clone(), theme::ERROR);
        self.dialog = Some(Dialog::Error(message));
    }

    // ---- results of the other threads --------------------------------------------------------

    fn handle_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Ports(ports) => self.ports_changed(ports),
            Event::FileChosen(path) => {
                self.choosing_file = false;
                if let Some(path) = path {
                    self.load(path);
                }
            }
            Event::Opened { number, result } if number == self.job => {
                self.loading = false;
                match result {
                    Ok(source) => self.source = Some(Arc::new(source)),
                    Err(e) => self.fail(format!("Can't open this file: {e}")),
                }
                // After a failure this brings the previous file back in line with the settings.
                if self.dialog.is_none() {
                    self.render();
                } else if self.source.is_some() {
                    let status = (self.status.clone(), self.status_color);
                    self.render();
                    (self.status, self.status_color) = status;
                }
            }
            Event::Rendered { number, result } if number == self.job => {
                self.rendering = false;
                match result {
                    Ok(upload) => self.show(upload),
                    Err(e) => {
                        self.preview = None; // or the previous file could still be uploaded
                        self.say(format!("Couldn't read the file: {e}"), theme::ERROR);
                    }
                }
            }
            Event::Opened { .. } | Event::Rendered { .. } => {} // outdated
            Event::Progress(done) => self.busy = Busy::Uploading(done),
            Event::Uploaded(result) => {
                self.busy = Busy::No;
                match result {
                    Ok(()) => self.say("Done! Your keyboard screen is updated.", theme::OK),
                    Err(Failure::NeedsAccess(port)) if linux_access::is_linux() => {
                        self.say("This needs a one-time permission.", theme::WARN);
                        self.dialog = Some(Dialog::AskAccess(port));
                    }
                    Err(Failure::NeedsAccess(port)) => {
                        self.fail(format!("Upload failed: no permission to open {port}"));
                    }
                    Err(Failure::Other(e)) => self.fail(format!("Upload failed: {e}")),
                }
            }
            Event::AccessSetUp(result) => {
                self.busy = Busy::No;
                match result {
                    Ok(message) => {
                        self.say(message, theme::OK);
                        self.upload();
                    }
                    Err(message) => self.fail(message),
                }
            }
        }
    }

    fn ports_changed(&mut self, ports: Ports) {
        let was_connected = self.connected_port().is_some();
        let first_scan = self.ports.is_none();
        if let Some(screen) = &ports.screen
            && !ports.all.contains(&self.port)
        {
            self.port.clone_from(screen);
        }
        self.ports = Some(ports);

        // Don't write over what an upload or a loaded file has to say.
        let idle = self.busy == Busy::No && !self.loading && self.source.is_none();
        let connected = self.connected_port().is_some();
        if idle && !connected {
            let text = "Connect the L99 with its USB cable (not the dongle or Bluetooth).";
            self.say(text, theme::WARN);
        } else if idle && !was_connected && !first_scan {
            self.say(
                "Keyboard connected. Drop a picture or GIF to get started.",
                theme::OK,
            );
        } else if self.can_upload() && self.status == READY {
            self.say_ready();
        }
    }

    fn say_ready(&mut self) {
        let color = if self.connected_port().is_some() {
            theme::OK
        } else {
            theme::WARN
        };
        self.say(READY, color);
    }

    fn show(&mut self, upload: Upload) {
        let size = [W as usize, H as usize];
        // Mipmaps keep the preview smooth when the window is small.
        let smooth = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
        let load = |frame: &image::RgbImage| {
            self.ctx
                .load_texture("frame", ColorImage::from_rgb(size, frame.as_raw()), smooth)
        };
        let textures = upload.frames.iter().map(load).collect();
        self.preview = Some(Preview {
            upload: Arc::new(upload),
            textures,
            started: Instant::now(),
        });
        if self.busy == Busy::No {
            self.say_ready();
        }
    }
}

const READY: &str = "Ready to upload.";

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        self.handle_input(ui.ctx());
        self.draw(ui);
    }

    /// Also runs while the window is minimized, so an upload's result isn't held up.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BACKGROUND.to_normalized_gamma_f32()
    }
}

impl App {
    fn handle_input(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let pressed = |key| {
            let shortcut = KeyboardShortcut::new(Modifiers::COMMAND, key);
            ctx.input_mut(|input| input.consume_shortcut(&shortcut))
        };
        let (open, upload) = (pressed(Key::O), pressed(Key::U));
        let dropped = ctx.input(|input| input.raw.dropped_files.first().cloned());
        if self.dialog.is_some() {
            return;
        }
        if open {
            self.choose_file();
        }
        if upload {
            self.upload();
        }
        if let Some(file) = dropped {
            self.load(file.path().to_owned());
        }
    }

    /// Make room when the advanced settings open.
    fn grow_window(&self, missing: f32) {
        let size = self.ctx.content_rect().size() + vec2(0.0, missing);
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }
}

#[cfg(test)]
mod tests;
