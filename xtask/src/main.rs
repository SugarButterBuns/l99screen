//! Builds the files for a release: `cargo xtask dist`.
//!
//! - Windows: `dist/L99_Screen-<version>-windows.exe`
//! - Linux: `dist/L99_Screen-<version>-x86_64.AppImage`

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::{env, fs};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const APPIMAGETOOL: &str = "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage";

fn main() -> ExitCode {
    let result = match env::args().nth(1).as_deref() {
        Some("dist") => dist(),
        _ => Err("usage: cargo xtask dist".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn dist() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent folder")?;
    env::set_current_dir(root)?;
    let version = version(&fs::read_to_string("Cargo.toml")?)?;
    fs::create_dir_all("dist")?;
    let file = if cfg!(windows) {
        windows(&version)?
    } else {
        appimage(&version)?
    };
    let size = fs::metadata(&file)?.len() as f64 / (1024.0 * 1024.0);
    println!("built {} ({size:.1} MB)", file.display());
    Ok(())
}

/// The first `version = "..."` in a Cargo.toml.
fn version(manifest: &str) -> Result<String> {
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'));
    Ok(version.ok_or("Cargo.toml has no version")?.to_owned())
}

fn run(command: &mut Command) -> Result<()> {
    println!("== {command:?}");
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{command:?} failed: {status}").into()),
        Err(e) => Err(format!("couldn't start {command:?}: {e}").into()),
    }
}

fn windows(version: &str) -> Result<PathBuf> {
    // Always the MSVC toolchain, even if another one is the default: only it puts the icon into
    // the program and links the C runtime into it.
    let target = "x86_64-pc-windows-msvc";
    run(Command::new("rustup").args([
        "run",
        &format!("stable-{target}"),
        "cargo",
        "build",
        "--release",
        "--locked",
        "--bin",
        "l99screen-gui",
        "--target",
        target,
    ]))?;
    let built = Path::new("target")
        .join(target)
        .join("release/l99screen-gui.exe");
    let file = PathBuf::from(format!("dist/L99_Screen-{version}-windows.exe"));
    fs::copy(built, &file)?;
    Ok(file)
}

fn appimage(version: &str) -> Result<PathBuf> {
    run(Command::new("cargo").args(["build", "--release", "--locked", "--bin", "l99screen-gui"]))?;

    let work = Path::new("target/appimage");
    let app = work.join("AppDir");
    if app.exists() {
        fs::remove_dir_all(&app)?;
    }
    for (from, to) in [
        // The program itself is what an AppImage starts. No launcher script is needed.
        ("target/release/l99screen-gui", "AppRun"),
        ("packaging/linux/l99screen.desktop", "l99screen.desktop"),
        (
            "packaging/linux/l99screen.desktop",
            "usr/share/applications/l99screen.desktop",
        ),
        ("packaging/linux/l99screen.png", "l99screen.png"),
        ("packaging/linux/l99screen.png", ".DirIcon"),
        (
            "packaging/linux/l99screen.png",
            "usr/share/icons/hicolor/256x256/apps/l99screen.png",
        ),
    ] {
        let to = app.join(to);
        fs::create_dir_all(to.parent().ok_or("no parent folder")?)?;
        fs::copy(from, to)?;
    }
    // Other users must be able to read it, whatever the umask here is.
    run(Command::new("chmod").arg("-R").arg("a+rX").arg(&app))?;

    let tool = work.join("appimagetool");
    if !tool.exists() {
        run(Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&tool)
            .arg(APPIMAGETOOL))?;
        run(Command::new("chmod").arg("+x").arg(&tool))?;
    }
    let file = PathBuf::from(format!("dist/L99_Screen-{version}-x86_64.AppImage"));
    run(Command::new(&tool)
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .env("ARCH", "x86_64")
        .arg("--no-appstream")
        .args([&app, &file]))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_version() {
        let manifest = "[package]\nname = \"a\"\nversion = \"2.0.0\"\n[x]\nversion = \"1\"";
        assert_eq!(super::version(manifest).unwrap(), "2.0.0");
        assert!(super::version("[workspace]").is_err());
    }
}
