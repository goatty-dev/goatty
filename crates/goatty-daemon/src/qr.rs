//! QR codes in the terminal, for phones (`goattyd net pair --qr`,
//! `goattyd ssh-code --qr`).
//!
//! Half blocks, two modules to a cell, so the code comes out square. The
//! colors are fixed (black on white, from the 256-color cube, which themes
//! don't change): many scanners refuse an inverted code, which is what one of
//! dark and light terminals would show in its own colors. For the same reason
//! they stay when the output is piped, as in `ssh host goattyd net pair --qr`.

use anyhow::{Context, Result, bail};
use qrcodegen::{QrCode, QrCodeEcc};

/// Light modules around the code; scanners need them (the standard says 4).
const QUIET: i32 = 4;
/// The widest code that is still drawn.
const MAX_WIDTH: usize = 80;
const COLORS: &str = "\x1b[38;5;16;48;5;231m";
const RESET: &str = "\x1b[0m";

/// `text` as lines of half blocks, colored and with the quiet zone.
pub fn draw(text: &str) -> Result<String> {
    // The lowest level: on a screen nothing is dirty or torn, and bigger
    // modules scan better. qrcodegen raises it where that costs no size.
    let code = QrCode::encode_text(text, QrCodeEcc::Low).ok().context("too much text for a QR code")?;
    let range = || -QUIET..code.size() + QUIET;
    if range().count() > MAX_WIDTH {
        bail!("the QR code would be {} columns wide, more than {MAX_WIDTH}", range().count());
    }
    let mut out = String::new();
    for y in range().step_by(2) {
        out.push_str(COLORS);
        // Outside the code `get_module` says light, also below an odd last row.
        out.extend(range().map(|x| match (code.get_module(x, y), code.get_module(x, y + 1)) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        }));
        // Reset before the newline, or the white runs on to the right edge.
        out.push_str(RESET);
        out.push('\n');
    }
    Ok(out)
}

/// Draw `text` on stdout.
pub fn print(text: &str) -> Result<()> {
    Ok(goatty_config::cli_style::print_always(&draw(text)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_code_with_its_quiet_zone() {
        // As long as pairing codes get: long names and both addresses.
        let text = format!("goatty-pair:{}", "Ab3_".repeat(60));
        let out = draw(&text).unwrap();
        let code = QrCode::encode_text(&text, QrCodeEcc::Low).unwrap();
        let width = (code.size() + 2 * QUIET) as usize;
        let mut modules: Vec<Vec<bool>> = Vec::new();
        for line in out.lines() {
            let cells = line.strip_prefix(COLORS).and_then(|l| l.strip_suffix(RESET)).expect("every line sets and resets its colors");
            assert_eq!(cells.chars().count(), width);
            assert!(width <= 80);
            modules.push(cells.chars().map(|c| matches!(c, '█' | '▀')).collect());
            modules.push(cells.chars().map(|c| matches!(c, '█' | '▄')).collect());
        }
        for (y, row) in modules.iter().enumerate() {
            for (x, &dark) in row.iter().enumerate() {
                assert_eq!(dark, code.get_module(x as i32 - QUIET, y as i32 - QUIET), "{x},{y}");
            }
        }
        assert!(modules.len() >= width, "the quiet zone below is there too");
        assert!(modules[..4].iter().flatten().all(|&dark| !dark));
    }

    #[test]
    fn too_wide_is_an_error() {
        assert!(draw(&"x".repeat(425)).is_ok(), "80 columns hold a version 13 code");
        assert!(draw(&"x".repeat(426)).is_err());
        assert!(draw(&"x".repeat(5000)).is_err());
    }
}
