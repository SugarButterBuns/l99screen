//! Slow work on other threads. Each reports back with an [`Event`], which also wakes the window.

use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use eframe::egui;

use crate::device::{self, Ports};
use crate::encode::{Fit, MAX_FRAMES, Rotation, Slot, Upload};
use crate::linux_access;
use crate::protocol::Error;
use crate::source::Source;

pub enum Event {
    Ports(Ports),
    /// `None` when the dialog was closed without choosing.
    FileChosen(Option<PathBuf>),
    Opened {
        number: u64,
        result: Result<Source, String>,
    },
    Rendered {
        number: u64,
        result: Result<Upload, String>,
    },
    /// Part of the upload that is done, 0 to 1.
    Progress(f32),
    Uploaded(Result<(), Failure>),
    AccessSetUp(Result<&'static str, String>),
}

pub enum Failure {
    /// Linux refused to open this port.
    NeedsAccess(String),
    Other(String),
}

/// Sends events to the window and wakes it.
#[derive(Clone)]
pub struct Reporter {
    events: Sender<Event>,
    ctx: egui::Context,
}

impl Reporter {
    pub fn new(events: Sender<Event>, ctx: egui::Context) -> Self {
        Self { events, ctx }
    }

    /// False once the window is gone.
    fn report(&self, event: Event) -> bool {
        let delivered = self.events.send(event).is_ok();
        self.ctx.request_repaint();
        delivered
    }
}

pub enum Job {
    Open {
        number: u64,
        path: PathBuf,
    },
    Render {
        number: u64,
        source: Arc<Source>,
        fit: Fit,
        rotation: Rotation,
        slot: Slot,
        delay: Option<u32>,
    },
}

/// Start the thread that reads and prepares files. It ends when the returned sender is dropped.
pub fn start_renderer(reporter: Reporter) -> Sender<Job> {
    let (sender, jobs) = mpsc::channel::<Job>();
    thread::spawn(move || {
        while let Ok(mut job) = jobs.recv() {
            // Only the newest job matters, for example while someone clicks through the settings.
            while let Ok(newer) = jobs.try_recv() {
                job = newer;
            }
            reporter.report(run_job(job));
        }
    });
    sender
}

fn run_job(job: Job) -> Event {
    match job {
        Job::Open { number, path } => Event::Opened {
            number,
            result: guarded(|| Source::open(&path)),
        },
        Job::Render {
            number,
            source,
            fit,
            rotation,
            slot,
            delay,
        } => {
            let result = guarded(|| match slot {
                Slot::Picture => Upload::still(&source, fit, rotation),
                Slot::Animation => Upload::animation(&source, fit, rotation, MAX_FRAMES, delay),
            });
            Event::Rendered { number, result }
        }
    }
}

/// Turn errors into text, including a panic: image decoders can panic on damaged files.
fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T, String> {
    match panic::catch_unwind(AssertUnwindSafe(work)) {
        Ok(result) => result.map_err(|e| crate::describe(&e)),
        Err(_) => Err("the file is damaged".to_owned()),
    }
}

/// Look every 2 seconds whether the keyboard was plugged in or out.
pub fn watch_ports(reporter: Reporter) {
    thread::spawn(move || {
        let mut last = None;
        loop {
            let ports = Ports::scan();
            if last.as_ref() != Some(&ports) {
                last = Some(ports.clone());
                if !reporter.report(Event::Ports(ports)) {
                    return;
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Show the system's file dialog.
pub fn choose_file(reporter: Reporter) {
    thread::spawn(move || {
        let path = rfd::FileDialog::new()
            .set_title("Choose a picture or GIF")
            .add_filter(
                "Images and animations",
                &["gif", "png", "jpg", "jpeg", "bmp", "webp", "apng"],
            )
            .add_filter("All files", &["*"])
            .pick_file();
        reporter.report(Event::FileChosen(path));
    });
}

pub fn upload(reporter: Reporter, port: Option<String>, upload: Arc<Upload>) {
    thread::spawn(move || {
        let send = || {
            let port = device::resolve(port.as_deref())?;
            device::open(&port)?.upload(upload.slot.address(), &upload.data, |done, total| {
                reporter.report(Event::Progress(done as f32 / total as f32));
            })
        };
        let result = send().map_err(|e| match e {
            Error::PermissionDenied { port } => Failure::NeedsAccess(port),
            other => Failure::Other(other.to_string()),
        });
        reporter.report(Event::Uploaded(result));
    });
}

/// Install the Linux permission, which asks for the user's password.
pub fn set_up_access(reporter: Reporter, port: String) {
    thread::spawn(move || {
        let result = linux_access::install_rule(false)
            .and_then(|message| linux_access::wait_for_access(&port).map(|()| message));
        reporter.report(Event::AccessSetUp(result));
    });
}
