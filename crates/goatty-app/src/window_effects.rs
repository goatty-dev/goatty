//! Platform and compositor capability detection for transparent and blurred
//! terminal windows (#377).
//!
//! GPUI supports transparent windows on macOS (Metal), Windows
//! (DirectComposition and `SetWindowCompositionAttribute`), Linux Wayland
//! (premultiplied alpha), and Linux X11 (32-bit ARGB visual when a compositor
//! is running).
//!
//! Background blur works natively through GPUI on:
//! - macOS (`NSVisualEffectView`),
//! - Windows 10 1809+ / 11 (Acrylic via `SetWindowCompositionAttribute`, unless
//!   `GPUI_DISABLE_DIRECT_COMPOSITION` is set),
//! - Linux Wayland compositors advertising `ext_background_effect_manager_v1`
//!   (KDE Plasma 6.3+/6.7+, Niri 26.04+, GNOME 51+, ...) or the legacy
//!   `org_kde_kwin_blur_manager`.
//!
//! On compositors that don't expose a client-driven blur protocol (Hyprland,
//! X11/picom, SwayFX, older Niri, GNOME < 51, COSMIC) — or on X11 without a
//! running compositor, or Windows with DirectComposition disabled — the
//! unsupported control is disabled in Settings with concise setup guidance.

use goatty_config::TerminalSettings;
use gpui::{App, Global, WindowBackgroundAppearance};

/// Copyable or descriptive instructions for configuring the desktop/compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupHelp {
    /// Short instruction line (e.g. which config file to edit).
    pub summary: &'static str,
    /// Optional copyable config lines shown in a monospace block.
    pub snippet: &'static [&'static str],
}

/// Whether `terminal.opacity` can make the window translucent here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpacitySupport {
    /// The opacity slider works directly.
    Supported { note: Option<&'static str> },
    /// Transparency cannot work in the current session; disable the slider.
    Unsupported { reason: &'static str, help: Option<SetupHelp> },
}

/// Whether `terminal.blur` can blur behind the window here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlurSupport {
    /// The blur toggle works directly via the OS or compositor protocol.
    Supported { note: &'static str },
    /// goatty's toggle has no protocol to drive here, but the compositor can
    /// blur translucent windows via its own configuration.
    CompositorManaged { reason: &'static str, help: SetupHelp },
    /// Background blur is not supported in the current session.
    Unsupported { reason: &'static str, help: Option<SetupHelp> },
}

/// Detected window-effect capabilities for the running session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEffects {
    pub opacity: OpacitySupport,
    pub blur: BlurSupport,
}

impl Global for WindowEffects {}

impl WindowEffects {
    /// Current capabilities from the GPUI global, falling back to the quick
    /// env-only initial estimate if `init` has not run yet (e.g. unit tests).
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_else(Self::initial)
    }

    /// Synchronous, zero-I/O initial capabilities from compile-time OS and
    /// environment variables. On Linux, `init`/`refresh` refine this on a
    /// background thread by probing the Wayland registry or X11 compositor.
    pub fn initial() -> Self {
        resolve(PlatformProbe::initial_from_env())
    }

    pub fn supports_opacity(&self) -> bool {
        matches!(self.opacity, OpacitySupport::Supported { .. })
    }

    pub fn supports_blur(&self) -> bool {
        matches!(self.blur, BlurSupport::Supported { .. })
    }

    /// The opacity the terminal should actually paint with: `1.0` when the
    /// platform cannot composite a transparent window, so the terminal never
    /// blends against an opaque fallback clear color.
    pub fn effective_opacity(&self, t: &TerminalSettings) -> f32 {
        if self.supports_opacity() { t.opacity } else { 1.0 }
    }

    /// The opacity the window's chrome (tab bar, sidebar, goatty's title
    /// bar) paints with: the terminal's with `terminal.translucent_chrome`
    /// (#415), else opaque.
    pub fn chrome_opacity(&self, t: &TerminalSettings) -> f32 {
        if t.translucent_chrome { self.effective_opacity(t) } else { 1.0 }
    }

    /// The GPUI `WindowBackgroundAppearance` to request for `t` on this session.
    pub fn background_appearance(&self, t: &TerminalSettings) -> WindowBackgroundAppearance {
        if !self.supports_opacity() || !t.is_transparent() {
            return WindowBackgroundAppearance::Opaque;
        }
        if t.blur && self.supports_blur() { WindowBackgroundAppearance::Blurred } else { WindowBackgroundAppearance::Transparent }
    }
}

/// Initialize the `WindowEffects` global at startup and start the non-blocking
/// display-server probe on Linux.
pub fn init(cx: &mut App) {
    let initial = WindowEffects::initial();
    cx.set_global(initial);
    refresh(cx);
}

/// Re-probe the running display server off the UI thread (Linux only) and
/// update the `WindowEffects` global if anything changed (e.g. the user
/// started `picom` while goatty was open).
pub fn refresh(cx: &mut App) {
    #[cfg(target_os = "linux")]
    {
        cx.spawn(async move |cx| {
            let probed = cx.background_executor().spawn(async { resolve(PlatformProbe::probe_linux()) }).await;
            cx.update(|cx| {
                let changed = cx.try_global::<WindowEffects>().is_none_or(|cur| cur != &probed);
                if changed {
                    log::info!("window effects: opacity={:?}, blur={:?}", probed.opacity, probed.blur);
                    cx.set_global(probed);
                }
            });
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

// ---- Platform & desktop detection -----------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Variants for other OSes are exercised in unit tests on every platform.
enum PlatformProbe {
    MacOs,
    Windows { direct_composition: bool },
    LinuxWayland { desktop: LinuxDesktop, blur_protocol: Option<WaylandBlurProtocol> },
    LinuxX11 { desktop: LinuxDesktop, compositor_running: bool },
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Constructed on Linux and in unit tests on every platform.
enum WaylandBlurProtocol {
    ExtBackgroundEffect,
    KdeBlur,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Constructed on Linux and in unit tests on every platform.
enum LinuxDesktop {
    Kde,
    Gnome,
    Hyprland,
    Niri,
    Sway,
    Cosmic,
    Xfce,
    Cinnamon,
    Mate,
    Other,
}

#[derive(Debug, Default)]
#[allow(dead_code)] // Used on Linux and in unit tests on every platform.
struct LinuxEnv {
    wayland_display: Option<String>,
    xdg_current_desktop: Option<String>,
    hyprland_sig: Option<String>,
    niri_socket: Option<String>,
    swaysock: Option<String>,
}

impl LinuxEnv {
    #[cfg(target_os = "linux")]
    fn from_process() -> Self {
        let non_empty = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Self {
            wayland_display: non_empty("WAYLAND_DISPLAY"),
            xdg_current_desktop: non_empty("XDG_CURRENT_DESKTOP"),
            hyprland_sig: non_empty("HYPRLAND_INSTANCE_SIGNATURE"),
            niri_socket: non_empty("NIRI_SOCKET"),
            swaysock: non_empty("SWAYSOCK"),
        }
    }
}

#[allow(dead_code)] // Used on Linux and in unit tests on every platform.
fn detect_linux_desktop(env: &LinuxEnv) -> LinuxDesktop {
    // Compositor-specific runtime sockets win over XDG_CURRENT_DESKTOP, which
    // minimal Arch/NixOS setups often leave unset.
    if env.hyprland_sig.is_some() {
        return LinuxDesktop::Hyprland;
    }
    if env.niri_socket.is_some() {
        return LinuxDesktop::Niri;
    }
    if env.swaysock.is_some() {
        return LinuxDesktop::Sway;
    }
    if let Some(raw) = &env.xdg_current_desktop {
        for part in raw.split(':') {
            let p = part.trim().to_ascii_lowercase();
            match p.as_str() {
                "kde" | "plasma" => return LinuxDesktop::Kde,
                "hyprland" => return LinuxDesktop::Hyprland,
                "niri" => return LinuxDesktop::Niri,
                "sway" => return LinuxDesktop::Sway,
                "cosmic" => return LinuxDesktop::Cosmic,
                "xfce" => return LinuxDesktop::Xfce,
                "cinnamon" | "x-cinnamon" => return LinuxDesktop::Cinnamon,
                "mate" => return LinuxDesktop::Mate,
                "gnome" | "ubuntu" => return LinuxDesktop::Gnome,
                _ => {}
            }
        }
    }
    LinuxDesktop::Other
}

impl PlatformProbe {
    fn initial_from_env() -> Self {
        #[cfg(target_os = "macos")]
        {
            PlatformProbe::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            let disabled = std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").is_ok_and(|v| v == "true" || v == "1");
            PlatformProbe::Windows { direct_composition: !disabled }
        }
        #[cfg(target_os = "linux")]
        {
            let env = LinuxEnv::from_process();
            let desktop = detect_linux_desktop(&env);
            if env.wayland_display.is_some() {
                // Before the async Wayland registry probe completes (< 1 ms),
                // optimistically assume KDE has blur so KWin windows don't flicker.
                let blur_protocol = match desktop {
                    LinuxDesktop::Kde => Some(WaylandBlurProtocol::ExtBackgroundEffect),
                    _ => None,
                };
                PlatformProbe::LinuxWayland { desktop, blur_protocol }
            } else {
                // Optimistically assume a compositor until the X11 probe checks `_NET_WM_CM_S<n>`.
                PlatformProbe::LinuxX11 { desktop, compositor_running: true }
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            PlatformProbe::Other
        }
    }

    #[cfg(target_os = "linux")]
    fn probe_linux() -> Self {
        let env = LinuxEnv::from_process();
        let desktop = detect_linux_desktop(&env);
        if let Some(display) = env.wayland_display.as_deref() {
            let blur_protocol = match probe_wayland_blur(display) {
                Some(caps) => caps.preferred(),
                None => {
                    // Couldn't inspect the Wayland socket (e.g. unusual sandbox):
                    // fall back to known desktop defaults.
                    match desktop {
                        LinuxDesktop::Kde => Some(WaylandBlurProtocol::ExtBackgroundEffect),
                        _ => None,
                    }
                }
            };
            PlatformProbe::LinuxWayland { desktop, blur_protocol }
        } else {
            // If we can't reach X11 to check, don't falsely lock the slider.
            let compositor_running = probe_x11_compositor().unwrap_or(true);
            PlatformProbe::LinuxX11 { desktop, compositor_running }
        }
    }
}

const HYPRLAND_BLUR_SNIPPET: &[&str] = &["decoration {", "    blur {", "        enabled = true", "    }", "}"];

const NIRI_BLUR_SNIPPET: &[&str] =
    &["window-rule {", r##"    match app-id=r#"^dev\.goatty\.goatty$"#"##, "    background-effect {", "        blur true", "    }", "}"];

const SWAYFX_BLUR_SNIPPET: &[&str] = &["blur enable"];

const PICOM_BLUR_SNIPPET: &[&str] = &[r#"blur-method = "dual_kawase";"#, "blur-strength = 5;", "blur-background = true;"];

const PICOM_START_SNIPPET: &[&str] = &["picom -b"];

fn resolve(probe: PlatformProbe) -> WindowEffects {
    match probe {
        PlatformProbe::MacOs => WindowEffects {
            opacity: OpacitySupport::Supported { note: None },
            blur: BlurSupport::Supported { note: "Frosted glass behind the window (follows macOS Reduce Transparency)" },
        },
        PlatformProbe::Windows { direct_composition: true } => WindowEffects {
            opacity: OpacitySupport::Supported { note: None },
            blur: BlurSupport::Supported {
                note: "Uses Windows Acrylic blur (needs Transparency effects on in Windows Settings → Personalization → Colors)",
            },
        },
        PlatformProbe::Windows { direct_composition: false } => WindowEffects {
            opacity: OpacitySupport::Unsupported {
                reason: "DirectComposition is disabled by GPUI_DISABLE_DIRECT_COMPOSITION, so windows can't be transparent",
                help: Some(SetupHelp {
                    summary: "Unset GPUI_DISABLE_DIRECT_COMPOSITION in your environment and restart goatty to enable transparency.",
                    snippet: &[],
                }),
            },
            blur: BlurSupport::Unsupported { reason: "Needs DirectComposition enabled", help: None },
        },
        PlatformProbe::LinuxWayland { desktop, blur_protocol } => {
            let opacity = OpacitySupport::Supported { note: None };
            let blur = match blur_protocol {
                Some(WaylandBlurProtocol::ExtBackgroundEffect) => {
                    let note = match desktop {
                        LinuxDesktop::Kde => "Uses KDE Plasma's background blur (ext-background-effect)",
                        LinuxDesktop::Niri => "Uses Niri's background blur (ext-background-effect)",
                        LinuxDesktop::Gnome => "Uses GNOME's background blur (ext-background-effect)",
                        LinuxDesktop::Hyprland => "Uses Hyprland's background blur (ext-background-effect)",
                        LinuxDesktop::Cosmic => "Uses COSMIC's background blur (ext-background-effect)",
                        _ => "Uses your compositor's background blur (ext-background-effect)",
                    };
                    BlurSupport::Supported { note }
                }
                Some(WaylandBlurProtocol::KdeBlur) => {
                    let note = match desktop {
                        LinuxDesktop::Kde => "Uses KDE Plasma's background blur",
                        _ => "Uses your compositor's background blur",
                    };
                    BlurSupport::Supported { note }
                }
                None => match desktop {
                    LinuxDesktop::Hyprland => BlurSupport::CompositorManaged {
                        reason: "Hyprland manages blur itself — lowering opacity above is enough when blur is enabled in Hyprland",
                        help: SetupHelp {
                            summary: "Add to ~/.config/hypr/hyprland.conf (app class is dev.goatty.goatty):",
                            snippet: HYPRLAND_BLUR_SNIPPET,
                        },
                    },
                    LinuxDesktop::Niri => BlurSupport::CompositorManaged {
                        reason: "This Niri session doesn't advertise ext-background-effect-v1 (added in Niri 26.04)",
                        help: SetupHelp {
                            summary: "Update to Niri 26.04+ to use this toggle directly, or add a window rule to ~/.config/niri/config.kdl:",
                            snippet: NIRI_BLUR_SNIPPET,
                        },
                    },
                    LinuxDesktop::Gnome => BlurSupport::Unsupported {
                        reason: "GNOME (Mutter) doesn't advertise ext-background-effect-v1 on this version yet",
                        help: Some(SetupHelp {
                            summary: "Native blur arrives in GNOME 51. On earlier versions (Ubuntu / Fedora Workstation), install the Blur my Shell extension and add dev.goatty.goatty to its Applications whitelist.",
                            snippet: &[],
                        }),
                    },
                    LinuxDesktop::Sway => BlurSupport::CompositorManaged {
                        reason: "Sway doesn't support window blur; SwayFX configures it in its own config",
                        help: SetupHelp { summary: "On SwayFX, add to ~/.config/sway/config:", snippet: SWAYFX_BLUR_SNIPPET },
                    },
                    LinuxDesktop::Cosmic => BlurSupport::Unsupported {
                        reason: "COSMIC doesn't advertise ext-background-effect-v1 yet, so goatty can't request blur",
                        help: None,
                    },
                    LinuxDesktop::Kde => BlurSupport::Unsupported {
                        reason: "KWin didn't advertise a blur protocol — check that the Blur desktop effect is enabled in System Settings",
                        help: None,
                    },
                    _ => BlurSupport::Unsupported {
                        reason: "Your Wayland compositor doesn't advertise ext-background-effect-v1 or kde-blur",
                        help: Some(SetupHelp {
                            summary: "If your compositor supports blur via window rules, match app-id dev.goatty.goatty.",
                            snippet: &[],
                        }),
                    },
                },
            };
            WindowEffects { opacity, blur }
        }
        PlatformProbe::LinuxX11 { desktop, compositor_running: true } => {
            let opacity = OpacitySupport::Supported { note: None };
            let blur = match desktop {
                LinuxDesktop::Kde => BlurSupport::CompositorManaged {
                    reason: "On X11, goatty can't request blur directly — switch to a Wayland session or configure KWin",
                    help: SetupHelp {
                        summary: "Use a Plasma Wayland session for per-window blur, or check System Settings → Window Management → Desktop Effects → Blur.",
                        snippet: &[],
                    },
                },
                LinuxDesktop::Xfce | LinuxDesktop::Cinnamon | LinuxDesktop::Mate => BlurSupport::Unsupported {
                    reason: "This desktop's built-in X11 compositor doesn't blur behind terminal windows",
                    help: Some(SetupHelp {
                        summary: "To blur behind translucent windows on X11, replace the built-in compositor with picom and enable dual_kawase blur.",
                        snippet: PICOM_BLUR_SNIPPET,
                    }),
                },
                _ => BlurSupport::CompositorManaged {
                    reason: "On X11, blur is configured in your compositor rather than by goatty",
                    help: SetupHelp {
                        summary: "With picom, add to ~/.config/picom.conf (WM_CLASS is dev.goatty.goatty):",
                        snippet: PICOM_BLUR_SNIPPET,
                    },
                },
            };
            WindowEffects { opacity, blur }
        }
        PlatformProbe::LinuxX11 { desktop, compositor_running: false } => {
            let help = match desktop {
                LinuxDesktop::Xfce => SetupHelp {
                    summary: "Turn on Display Compositing in Settings → Window Manager Tweaks → Compositor, then reopen this window.",
                    snippet: &[],
                },
                LinuxDesktop::Mate => {
                    SetupHelp { summary: "Enable compositing in MATE Tweak → Windows, then reopen this window.", snippet: &[] }
                }
                LinuxDesktop::Kde => SetupHelp {
                    summary: "Enable the compositor in System Settings → Display and Monitor → Compositor, then reopen this window.",
                    snippet: &[],
                },
                _ => SetupHelp { summary: "Start an X11 compositor such as picom, then reopen this window:", snippet: PICOM_START_SNIPPET },
            };
            WindowEffects {
                opacity: OpacitySupport::Unsupported {
                    reason: "No X11 compositor is running, so windows can't be transparent",
                    help: Some(help),
                },
                blur: BlurSupport::Unsupported { reason: "Needs a running X11 compositor with blur enabled", help: None },
            }
        }
        PlatformProbe::Other => WindowEffects {
            opacity: OpacitySupport::Unsupported { reason: "Window transparency isn't supported on this platform", help: None },
            blur: BlurSupport::Unsupported { reason: "Window blur isn't supported on this platform", help: None },
        },
    }
}

// ---- Wayland blur-protocol wire probe (Linux) -----------------------------

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Used on Linux and in unit tests on every platform.
struct WaylandBlurCaps {
    ext_background_effect: bool,
    kde_blur: bool,
}

impl WaylandBlurCaps {
    #[allow(dead_code)] // Used on Linux and in cross-platform unit tests.
    fn preferred(self) -> Option<WaylandBlurProtocol> {
        if self.ext_background_effect {
            Some(WaylandBlurProtocol::ExtBackgroundEffect)
        } else if self.kde_blur {
            Some(WaylandBlurProtocol::KdeBlur)
        } else {
            None
        }
    }
}

/// Connect to the Wayland display socket, request `wl_display.get_registry` +
/// `wl_display.sync`, and read advertised globals until `wl_callback.done`.
/// Pure std Unix-socket I/O: no extra dependencies, bounded timeouts and size.
#[cfg(target_os = "linux")]
fn probe_wayland_blur(display: &str) -> Option<WaylandBlurCaps> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    let path = if display.starts_with('/') {
        PathBuf::from(display)
    } else {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")?;
        if runtime_dir.is_empty() {
            return None;
        }
        PathBuf::from(runtime_dir).join(display)
    };
    let mut stream =
        UnixStream::connect(&path).inspect_err(|e| log::debug!("wayland blur probe: couldn't connect to {}: {e}", path.display())).ok()?;
    let timeout = Duration::from_millis(500);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut req = [0u8; 24];
    // wl_display(1).get_registry(opcode=1, size=12, new_id=2)
    req[0..4].copy_from_slice(&1u32.to_ne_bytes());
    req[4..8].copy_from_slice(&((12u32 << 16) | 1).to_ne_bytes());
    req[8..12].copy_from_slice(&2u32.to_ne_bytes());
    // wl_display(1).sync(opcode=0, size=12, new_id=3)
    req[12..16].copy_from_slice(&1u32.to_ne_bytes());
    req[16..20].copy_from_slice(&(12u32 << 16).to_ne_bytes());
    req[20..24].copy_from_slice(&3u32.to_ne_bytes());
    stream.write_all(&req).ok()?;

    parse_wayland_events(&mut stream)
}

/// Parse Wayland wire events from `reader` until `wl_callback(3).done` arrives.
#[allow(dead_code)] // Used on Linux and tested on every platform.
fn parse_wayland_events(reader: &mut impl std::io::Read) -> Option<WaylandBlurCaps> {
    const MAX_BYTES: usize = 512 * 1024;
    const MAX_MSG: usize = 64 * 1024;

    let mut caps = WaylandBlurCaps::default();
    let mut total_read = 0usize;
    let mut hdr = [0u8; 8];
    let mut payload = Vec::new();

    loop {
        reader.read_exact(&mut hdr).ok()?;
        let object_id = u32::from_ne_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let word1 = u32::from_ne_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        let size = (word1 >> 16) as usize;
        let opcode = word1 & 0xffff;
        if !(8..=MAX_MSG).contains(&size) {
            return None;
        }
        total_read = total_read.saturating_add(size);
        if total_read > MAX_BYTES {
            return None;
        }
        let body_len = size - 8;
        payload.resize(body_len, 0);
        if body_len > 0 {
            reader.read_exact(&mut payload).ok()?;
        }

        match (object_id, opcode) {
            // wl_display::error
            (1, 0) => return None,
            // wl_registry::global(name: u32, interface: string, version: u32)
            (2, 0) if payload.len() >= 8 => {
                let str_len = u32::from_ne_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
                if str_len > 0 && 8 + str_len <= payload.len() {
                    let iface = &payload[8..8 + str_len - 1];
                    if iface == b"ext_background_effect_manager_v1" {
                        caps.ext_background_effect = true;
                    } else if iface == b"org_kde_kwin_blur_manager" {
                        caps.kde_blur = true;
                    }
                }
            }
            // wl_callback::done
            (3, 0) => return Some(caps),
            _ => {}
        }
    }
}

// ---- X11 compositor probe (Linux) -----------------------------------------

/// Check whether an EWMH composite manager owns `_NET_WM_CM_S<screen>`.
#[cfg(target_os = "linux")]
fn probe_x11_compositor() -> Option<bool> {
    use x11rb::protocol::xproto::ConnectionExt;

    let (conn, screen) = x11rb::connect(None).inspect_err(|e| log::debug!("x11 compositor probe: couldn't connect: {e}")).ok()?;
    let atom_name = format!("_NET_WM_CM_S{screen}");
    let atom = conn.intern_atom(false, atom_name.as_bytes()).ok()?.reply().ok()?.atom;
    let owner = conn.get_selection_owner(atom).ok()?.reply().ok()?.owner;
    Some(owner != x11rb::NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_wl_global(name: u32, iface: &str, version: u32) -> Vec<u8> {
        let str_len = iface.len() + 1; // NUL-terminated
        let padded = (str_len + 3) & !3;
        let size = 8 + 4 + 4 + padded + 4;
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&2u32.to_ne_bytes()); // wl_registry = 2
        out.extend_from_slice(&((size as u32) << 16).to_ne_bytes()); // opcode 0 = global
        out.extend_from_slice(&name.to_ne_bytes());
        out.extend_from_slice(&(str_len as u32).to_ne_bytes());
        out.extend_from_slice(iface.as_bytes());
        out.push(0);
        out.resize(8 + 4 + 4 + padded, 0);
        out.extend_from_slice(&version.to_ne_bytes());
        out
    }

    fn encode_wl_callback_done(serial: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&3u32.to_ne_bytes()); // wl_callback = 3
        out.extend_from_slice(&(12u32 << 16).to_ne_bytes()); // opcode 0 = done
        out.extend_from_slice(&serial.to_ne_bytes());
        out
    }

    #[test]
    fn parses_wayland_blur_globals() {
        let mut buf = Vec::new();
        buf.extend(encode_wl_global(1, "wl_compositor", 6));
        buf.extend(encode_wl_global(2, "org_kde_kwin_blur_manager", 1));
        buf.extend(encode_wl_global(3, "ext_background_effect_manager_v1", 1));
        buf.extend(encode_wl_callback_done(42));

        let caps = parse_wayland_events(&mut buf.as_slice()).unwrap();
        assert!(caps.ext_background_effect);
        assert!(caps.kde_blur);
        assert_eq!(caps.preferred(), Some(WaylandBlurProtocol::ExtBackgroundEffect));

        let mut kde_only = Vec::new();
        kde_only.extend(encode_wl_global(1, "org_kde_kwin_blur_manager", 1));
        kde_only.extend(encode_wl_callback_done(1));
        assert_eq!(parse_wayland_events(&mut kde_only.as_slice()).unwrap().preferred(), Some(WaylandBlurProtocol::KdeBlur));

        let mut none = Vec::new();
        none.extend(encode_wl_global(1, "wl_compositor", 5));
        none.extend(encode_wl_callback_done(1));
        assert_eq!(parse_wayland_events(&mut none.as_slice()).unwrap().preferred(), None);
    }

    #[test]
    fn rejects_truncated_or_error_wayland_stream() {
        let mut err = Vec::new();
        err.extend_from_slice(&1u32.to_ne_bytes()); // wl_display = 1
        err.extend_from_slice(&(12u32 << 16).to_ne_bytes()); // opcode 0 = error
        err.extend_from_slice(&0u32.to_ne_bytes());
        assert_eq!(parse_wayland_events(&mut err.as_slice()), None);
        assert_eq!(parse_wayland_events(&mut [0u8; 4].as_slice()), None);
    }

    #[test]
    fn detects_linux_desktops_and_compositors() {
        assert_eq!(detect_linux_desktop(&LinuxEnv { hyprland_sig: Some("abc".into()), ..Default::default() }), LinuxDesktop::Hyprland);
        assert_eq!(
            detect_linux_desktop(&LinuxEnv { niri_socket: Some("/run/user/1000/niri.sock".into()), ..Default::default() }),
            LinuxDesktop::Niri
        );
        assert_eq!(detect_linux_desktop(&LinuxEnv { swaysock: Some("/tmp/sway.sock".into()), ..Default::default() }), LinuxDesktop::Sway);
        assert_eq!(
            detect_linux_desktop(&LinuxEnv { xdg_current_desktop: Some("ubuntu:GNOME".into()), ..Default::default() }),
            LinuxDesktop::Gnome
        );
        assert_eq!(detect_linux_desktop(&LinuxEnv { xdg_current_desktop: Some("KDE".into()), ..Default::default() }), LinuxDesktop::Kde);
        assert_eq!(
            detect_linux_desktop(&LinuxEnv { xdg_current_desktop: Some("COSMIC".into()), ..Default::default() }),
            LinuxDesktop::Cosmic
        );
        assert_eq!(
            detect_linux_desktop(&LinuxEnv { xdg_current_desktop: Some("X-Cinnamon".into()), ..Default::default() }),
            LinuxDesktop::Cinnamon
        );
        assert_eq!(detect_linux_desktop(&LinuxEnv::default()), LinuxDesktop::Other);
    }

    #[test]
    fn platform_support_matrix_and_background_appearance() {
        let transparent_blur = TerminalSettings { opacity: 0.85, blur: true, ..TerminalSettings::default() };
        let transparent_only = TerminalSettings { opacity: 0.85, blur: false, ..TerminalSettings::default() };
        let opaque = TerminalSettings { opacity: 1.0, blur: true, ..TerminalSettings::default() };

        // macOS and Windows (DirectComposition on) support both opacity and blur.
        for probe in [PlatformProbe::MacOs, PlatformProbe::Windows { direct_composition: true }] {
            let fx = resolve(probe);
            assert!(fx.supports_opacity());
            assert!(fx.supports_blur());
            assert_eq!(fx.effective_opacity(&transparent_blur), 0.85);
            assert_eq!(fx.chrome_opacity(&transparent_blur), 0.85);
            let terminal_only = TerminalSettings { translucent_chrome: false, ..transparent_blur.clone() };
            assert_eq!(fx.chrome_opacity(&terminal_only), 1.0);
            assert_eq!(fx.background_appearance(&transparent_blur), WindowBackgroundAppearance::Blurred);
            assert_eq!(fx.background_appearance(&transparent_only), WindowBackgroundAppearance::Transparent);
            assert_eq!(fx.background_appearance(&opaque), WindowBackgroundAppearance::Opaque);
        }

        // Windows without DirectComposition disables both and keeps the window opaque.
        let win_no_dc = resolve(PlatformProbe::Windows { direct_composition: false });
        assert!(!win_no_dc.supports_opacity());
        assert!(!win_no_dc.supports_blur());
        assert_eq!(win_no_dc.effective_opacity(&transparent_blur), 1.0);
        assert_eq!(win_no_dc.chrome_opacity(&transparent_blur), 1.0);
        assert_eq!(win_no_dc.background_appearance(&transparent_blur), WindowBackgroundAppearance::Opaque);

        // Wayland with ext-background-effect (KDE Plasma, Niri 26.04+, GNOME 51+) supports both.
        let niri_new = resolve(PlatformProbe::LinuxWayland {
            desktop: LinuxDesktop::Niri,
            blur_protocol: Some(WaylandBlurProtocol::ExtBackgroundEffect),
        });
        assert!(niri_new.supports_opacity());
        assert!(niri_new.supports_blur());
        assert_eq!(niri_new.background_appearance(&transparent_blur), WindowBackgroundAppearance::Blurred);

        // Hyprland without ext-background-effect supports opacity and gives compositor-managed blur help.
        let hypr = resolve(PlatformProbe::LinuxWayland { desktop: LinuxDesktop::Hyprland, blur_protocol: None });
        assert!(hypr.supports_opacity());
        assert!(!hypr.supports_blur());
        assert!(matches!(hypr.blur, BlurSupport::CompositorManaged { .. }));
        assert_eq!(hypr.background_appearance(&transparent_blur), WindowBackgroundAppearance::Transparent);

        // GNOME without ext-background-effect supports opacity, disables blur with guidance.
        let gnome = resolve(PlatformProbe::LinuxWayland { desktop: LinuxDesktop::Gnome, blur_protocol: None });
        assert!(gnome.supports_opacity());
        assert!(!gnome.supports_blur());
        assert!(matches!(gnome.blur, BlurSupport::Unsupported { help: Some(_), .. }));

        // X11 with compositor supports opacity; blur is compositor-managed.
        let x11_cm = resolve(PlatformProbe::LinuxX11 { desktop: LinuxDesktop::Other, compositor_running: true });
        assert!(x11_cm.supports_opacity());
        assert!(!x11_cm.supports_blur());
        assert_eq!(x11_cm.background_appearance(&transparent_blur), WindowBackgroundAppearance::Transparent);

        // X11 without compositor disables both opacity and blur.
        let x11_no_cm = resolve(PlatformProbe::LinuxX11 { desktop: LinuxDesktop::Other, compositor_running: false });
        assert!(!x11_no_cm.supports_opacity());
        assert!(!x11_no_cm.supports_blur());
        assert_eq!(x11_no_cm.effective_opacity(&transparent_blur), 1.0);
        assert_eq!(x11_no_cm.background_appearance(&transparent_blur), WindowBackgroundAppearance::Opaque);
    }
}
