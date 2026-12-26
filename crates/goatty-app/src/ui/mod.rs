//! goatty's own UI pieces (outside the terminal grid): colors derived from
//! the terminal theme, basic controls, a text field, a color picker, icons.

pub mod brand;
pub mod color_picker;
pub mod context_menu;
pub mod controls;
pub mod dialog;
pub mod focus;
pub mod gallery;
pub mod icons;
pub mod previews;
pub mod prompt_preview;
pub mod qr;
pub mod smooth_scroll;
pub mod style;
pub mod text_input;

/// The keystroke for a fixed binding of goatty's own UI: `mac` on macOS,
/// `other` elsewhere (Cmd+C there, Ctrl+C here; Option+arrows move by word
/// on a Mac, Ctrl+arrows elsewhere).
pub const fn platform_key(other: &'static str, mac: &'static str) -> &'static str {
    if cfg!(target_os = "macos") { mac } else { other }
}
