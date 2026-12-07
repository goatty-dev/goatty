//! `goatty shortcut-id LNK...` (hidden): give the installer's Start Menu and
//! desktop shortcuts goatty's App User Model ID.
//!
//! goatty names its process `dev.goatty.goatty` (`agent::notify::init`), so
//! Windows groups its windows on the taskbar by that ID. A pinned goatty and
//! its windows share one taskbar button only when the shortcut carries the
//! same ID. The MSI used to set it with a `ShortcutProperty`, but Windows
//! Installer writes it right after creating the shortcut, while the Start
//! menu may still have the new shortcut open (it looks at the freshly
//! installed goatty.exe, which takes a while): the write then fails with a
//! sharing violation, the install stops on "Warning 1946", and the shortcut
//! stays without the ID. So the MSI runs this once the install is done
//! (`packaging/windows/goatty.wxs`), and it retries while the shortcut is in
//! use.
//!
//! It only changes a shortcut that points at this goatty.exe, and skips one
//! that doesn't exist (the desktop shortcut is optional).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, PROPERTYKEY};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, STGM_READWRITE,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHStrDupW, ShellLink};
use windows::core::{HRESULT, HSTRING, Interface};

/// The ID goatty gives its process (`agent::notify::init`).
const APP_ID: &str = "dev.goatty.goatty";

/// `PKEY_AppUserModel_ID` (propkey.h).
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY =
    PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// How long to keep trying while something else has the shortcut open.
const IN_USE_TIMEOUT: Duration = Duration::from_secs(10);

/// Give each shortcut in `lnks` goatty's App User Model ID (see [`set_id`]),
/// skipping missing ones. Tries all of them before reporting a failure.
pub fn set_ids(lnks: &[PathBuf]) -> anyhow::Result<()> {
    let mut failed = 0;
    for lnk in lnks {
        if !lnk.exists() {
            println!("{}: no shortcut, skipped", lnk.display());
            continue;
        }
        if let Err(e) = set_id(lnk) {
            eprintln!("{e:#}");
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("{failed} of {} shortcuts didn't get the App User Model ID", lnks.len());
    }
    Ok(())
}

/// Give the shortcut at `lnk` goatty's App User Model ID, if it points at
/// this goatty.exe.
pub fn set_id(lnk: &Path) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("finding goatty.exe")?;
    let outcome =
        set_id_retrying(lnk, &exe, IN_USE_TIMEOUT).with_context(|| format!("giving {} the App User Model ID {APP_ID}", lnk.display()))?;
    match outcome {
        Outcome::Set => println!("{}: App User Model ID set to {APP_ID}", lnk.display()),
        Outcome::AlreadySet => println!("{}: App User Model ID is already {APP_ID}", lnk.display()),
        Outcome::NotOurs => bail!("{} doesn't point at {}", lnk.display(), exe.display()),
    }
    Ok(())
}

fn set_id_retrying(lnk: &Path, exe: &Path, timeout: Duration) -> windows::core::Result<Outcome> {
    let deadline = Instant::now() + timeout;
    loop {
        match repair(lnk, exe) {
            Err(e) if in_use(e.code()) && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            other => return other,
        }
    }
}

/// The sharing violation Windows Installer reported as "HRESULT 32", as a
/// Win32 error or as the storage error it maps to.
fn in_use(code: HRESULT) -> bool {
    const STG_E_SHAREVIOLATION: HRESULT = HRESULT(0x8003_0020_u32 as i32);
    code == HRESULT::from_win32(ERROR_SHARING_VIOLATION.0) || code == STG_E_SHAREVIOLATION
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Set,
    AlreadySet,
    NotOurs,
}

fn repair(lnk: &Path, exe: &Path) -> windows::core::Result<Outcome> {
    // SAFETY: COM is initialised for this thread only, and uninitialised by
    // `Com`'s drop after every interface below has been released.
    let _com = unsafe { Com::init()? };
    // SAFETY: plain COM calls on interfaces this function owns; every buffer
    // passed in outlives the call, and every string COM allocates is freed.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        let path = HSTRING::from(lnk.as_os_str());
        file.Load(&path, STGM_READWRITE)?;

        let mut target = [0u16; 32768];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        let len = target.iter().position(|&c| c == 0).unwrap_or(target.len());
        let target = PathBuf::from(String::from_utf16_lossy(&target[..len]));
        if !same_file(&target, exe) {
            return Ok(Outcome::NotOurs);
        }

        let store: IPropertyStore = link.cast()?;
        if read_id(&store)?.as_deref() == Some(APP_ID) {
            return Ok(Outcome::AlreadySet);
        }

        let mut value = PROPVARIANT::default();
        (*value.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*value.Anonymous.Anonymous).Anonymous.pwszVal = SHStrDupW(&HSTRING::from(APP_ID))?;
        let set = store.SetValue(&PKEY_APP_USER_MODEL_ID, &value);
        let _ = PropVariantClear(&mut value);
        set?;
        store.Commit()?;
        file.Save(&path, true)?;
        Ok(Outcome::Set)
    }
}

/// The shortcut's App User Model ID, if it has one.
///
/// # Safety
/// COM must be initialised on this thread.
unsafe fn read_id(store: &IPropertyStore) -> windows::core::Result<Option<String>> {
    // SAFETY: `GetValue` hands over a copy that `PropVariantClear` frees; the
    // string is read (as the `vt` says it is one) before that.
    unsafe {
        let mut value = store.GetValue(&PKEY_APP_USER_MODEL_ID)?;
        let inner = &value.Anonymous.Anonymous;
        let id =
            (inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null()).then(|| inner.Anonymous.pwszVal.to_string().unwrap_or_default());
        let _ = PropVariantClear(&mut value);
        Ok(id.filter(|id| !id.is_empty()))
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
    }
}

/// COM for the current thread, for as long as it lives.
struct Com;

impl Com {
    /// # Safety
    /// Drop it on the thread that made it, after the COM objects it was for.
    unsafe fn init() -> windows::core::Result<Self> {
        // SAFETY: the caller keeps the pairing with `CoUninitialize` on this thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful `CoInitializeEx` in `init`.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shortcut to `exe` at `lnk`, the way the MSI makes it: no ID.
    fn make_shortcut(lnk: &Path, exe: &Path) {
        // SAFETY: as in `repair`.
        let _com = unsafe { Com::init() }.unwrap();
        // SAFETY: as in `repair`.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(exe.as_os_str())).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(&HSTRING::from(lnk.as_os_str()), true).unwrap();
        }
    }

    fn app_id(lnk: &Path) -> Option<String> {
        // SAFETY: as in `repair`.
        let _com = unsafe { Com::init() }.unwrap();
        // SAFETY: as in `repair`.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Load(&HSTRING::from(lnk.as_os_str()), STGM_READWRITE).unwrap();
            read_id(&link.cast().unwrap()).unwrap()
        }
    }

    #[test]
    fn sets_the_id_on_its_own_shortcut_once() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goatty.exe");
        std::fs::write(&exe, b"").unwrap();
        let lnk = dir.path().join("goatty.lnk");
        make_shortcut(&lnk, &exe);
        assert_eq!(app_id(&lnk), None);

        assert_eq!(repair(&lnk, &exe).unwrap(), Outcome::Set);
        assert_eq!(app_id(&lnk).as_deref(), Some(APP_ID));
        assert_eq!(repair(&lnk, &exe).unwrap(), Outcome::AlreadySet);
    }

    #[test]
    fn leaves_other_shortcuts_alone() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other.exe");
        std::fs::write(&other, b"").unwrap();
        let exe = dir.path().join("goatty.exe");
        std::fs::write(&exe, b"").unwrap();
        let lnk = dir.path().join("goatty.lnk");
        make_shortcut(&lnk, &other);

        assert_eq!(repair(&lnk, &exe).unwrap(), Outcome::NotOurs);
        assert_eq!(app_id(&lnk), None);
    }

    #[test]
    fn waits_while_the_shortcut_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goatty.exe");
        std::fs::write(&exe, b"").unwrap();
        let lnk = dir.path().join("goatty.lnk");
        make_shortcut(&lnk, &exe);

        // Open with no sharing, the way the Start menu holds a new shortcut.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&lnk).unwrap();
        let err = repair(&lnk, &exe).unwrap_err();
        assert!(in_use(err.code()), "{err}");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            drop(held);
        });
        assert_eq!(set_id_retrying(&lnk, &exe, Duration::from_secs(10)).unwrap(), Outcome::Set);
        release.join().unwrap();
        assert_eq!(app_id(&lnk).as_deref(), Some(APP_ID));
    }
}
