//! `l99screen-gui [file]`: the window, without a console on Windows.
//!
//! This is also the program inside the Linux AppImage, where the command line works too:
//! `./L99_Screen.AppImage image picture.jpg`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    let first = std::env::args_os().nth(1);
    if cfg!(target_os = "linux")
        && first
            .as_ref()
            .is_some_and(|arg| l99screen::cli::handles(arg))
    {
        return l99screen::cli::main();
    }
    match l99screen::gui::run(first.map(Into::into)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let message = format!("L99 Screen couldn't open its window:\n{e:#}");
            eprintln!("{message}");
            // There may be no console to read that in.
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("L99 Screen")
                .set_description(message)
                .show();
            ExitCode::FAILURE
        }
    }
}
