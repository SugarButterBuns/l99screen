//! Uploader for the screen of the AULA L99 keyboard.
//!
//! The path of a picture through the crate:
//! [`source`] reads the file, [`encode`] fits it to the screen (scaling in [`resample`],
//! colour reduction in [`quantize`]) and builds the bytes the keyboard stores, and
//! [`protocol`] sends them through the serial port that [`device`] found.

pub mod cli;
pub mod device;
pub mod encode;
pub mod gui;
pub mod linux_access;
pub mod protocol;
pub mod quantize;
pub mod resample;
pub mod source;

/// An error and its causes on one line. A cause whose text the line already has is left out,
/// because some libraries repeat the cause in their own message.
pub fn describe(error: &anyhow::Error) -> String {
    let mut line = String::new();
    for cause in error.chain() {
        let text = cause.to_string();
        let text = text.trim_end_matches('.');
        if line.is_empty() {
            line = text.to_owned();
        } else if !line.contains(text) {
            line = format!("{line}: {text}");
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;

    #[test]
    fn causes_are_not_repeated() {
        let error = anyhow!("disk full.")
            .context("can't write a.png: disk full.")
            .context("no preview");
        assert_eq!(
            super::describe(&error),
            "no preview: can't write a.png: disk full"
        );
    }
}
