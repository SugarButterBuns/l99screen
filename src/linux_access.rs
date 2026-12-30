//! One-time Linux permission setup, done by the app itself.
//!
//! Linux only lets root (and the group uucp or dialout) open `/dev/ttyACM*`. Instead of asking the
//! user to install a udev rule by hand, the app asks for their password once (pkexec, a graphical
//! prompt, or sudo in a terminal), installs the rule and applies it to the connected keyboard, so
//! it works straight away without replugging.

use std::env;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::device;
use crate::protocol::Error;

pub const RULE_PATH: &str = "/etc/udev/rules.d/70-aula-l99-screen.rules";
pub const RULE: &str = include_str!("../packaging/linux/70-aula-l99-screen.rules");

/// Run as root with the rule as `$1`. The first line removes the file of version 0.1.0, whose
/// number was too high to have any effect.
const INSTALL_SCRIPT: &str = "set -e
rm -f /etc/udev/rules.d/99-aula-l99-screen.rules
printf %s \"$1\" > \"$2\"
chmod 644 \"$2\"
udevadm control --reload
udevadm trigger --action=change --subsystem-match=tty
udevadm trigger --action=change --subsystem-match=usb --attr-match=idVendor=eeef
udevadm settle --timeout=5 || true";

pub fn is_linux() -> bool {
    cfg!(target_os = "linux")
}

fn on_path(program: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Install the udev rule as root. Returns a message for the user, also when it fails.
///
/// `in_terminal` allows asking for the password with sudo when there is no graphical prompt.
pub fn install_rule(in_terminal: bool) -> Result<&'static str, String> {
    let has_display = ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|v| env::var_os(v).is_some_and(|v| !v.is_empty()));
    let tool = if has_display && on_path("pkexec") {
        "pkexec"
    } else if in_terminal && on_path("sudo") {
        "sudo"
    } else {
        return Err(format!(
            "Couldn't ask for your password (no pkexec or sudo available). Run:\n  \
             l99screen udev-rule | sudo tee {RULE_PATH}\n  \
             sudo udevadm control --reload && sudo udevadm trigger"
        ));
    };

    let mut command = Command::new(tool);
    command.args(["/bin/sh", "-c", INSTALL_SCRIPT, "sh", RULE, RULE_PATH]);
    // In a terminal the user should see sudo's prompt and messages; elsewhere collect them.
    let result = if in_terminal {
        command.status().map(|status| (status, String::new()))
    } else {
        command.stdin(Stdio::null()).output().map(|out| {
            (
                out.status,
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            )
        })
    };
    let (status, messages) = result.map_err(|e| format!("couldn't run {tool}: {e}"))?;
    match status.code() {
        Some(0) => Ok("Permission set up. You won't be asked again."),
        // pkexec's codes for "dialog closed" and "not authorized"
        Some(126 | 127) if tool == "pkexec" => Err("Permission setup was cancelled.".to_owned()),
        _ => Err(format!("Permission setup failed ({status}). {messages}")
            .trim_end()
            .to_owned()),
    }
}

/// Wait until the freshly installed rule has reached the port.
pub fn wait_for_access(port: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Err(Error::PermissionDenied { .. }) = device::open(port) {
        if Instant::now() > deadline {
            return Err("Permission was installed but the port is still locked. \
                        Unplug and replug the keyboard, then upload again."
                .to_owned());
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}
