//! A phone, and what's on its screen, for the tests with a real host.
#![allow(dead_code, reason = "not every test file uses everything")]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use gm_cli::paint::{Painter, Picture};
use gm_cli::{Desktop, answer_all};
use goatty_mobile_core::conn::{HostView, Phase};
use goatty_mobile_core::hosts::Host;
use goatty_mobile_core::keybar::KeyAction;
use goatty_mobile_core::pane::{CellSize, PaneLink};
use goatty_mobile_core::{App, Pane};
use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};

pub const PASSWORD: &str = "goatty-test";
pub const SIZE: CellSize = CellSize { cols: 60, rows: 20, cell_width: 10, cell_height: 20 };

/// Held for writing by tests that change the host's network or keys.
pub static HOST: RwLock<()> = RwLock::new(());

/// 2200 and 2201, unless another test host is meant (see `run.sh`).
pub fn port(port: u16) -> u16 {
    std::env::var("TESTHOST_PORT").map_or(port, |p| p.parse::<u16>().unwrap() + port - 2200)
}

pub fn testhost(what: &str) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testhost/run.sh");
    assert!(Command::new("sh").arg(script).arg(what).status().unwrap().success(), "run.sh {what}");
}

pub fn in_host(script: &str) -> String {
    let name = std::env::var("TESTHOST_NAME").unwrap_or("goatty-mobile-testhost".into());
    let out = Command::new("docker").args(["exec", &name, "sh", "-c", script]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub struct Phone {
    pub app: Arc<App>,
    pub os: Arc<Desktop>,
    pub host: String,
    pub dir: tempfile::TempDir,
}

/// A saved host of the test container.
pub fn host(user: &str) -> Host {
    Host { name: user.into(), ..Host::new("127.0.0.1", port(2200), user) }
}

pub fn phone(user: &str) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let (app, os) = Desktop::app(dir.path().to_path_buf()).unwrap();
    let host = app.save_host(host(user), None).unwrap();
    Phone { app, os, host, dir }
}

impl Phone {
    pub fn view(&self) -> HostView {
        self.app.hosts().into_iter().find(|h| h.host.id == self.host).unwrap()
    }

    /// Connect, answering questions, until something is settled.
    pub fn connect(&self) -> HostView {
        self.app.connect(self.host.clone());
        self.settle(Duration::from_secs(30))
    }

    pub fn settle(&self, limit: Duration) -> HostView {
        let settled = self.os.wait_for(limit, || {
            answer_all(&self.app, PASSWORD);
            let v = self.view();
            (!matches!(v.phase, Phase::Connecting | Phase::Installing { .. } | Phase::Reconnecting { .. })).then_some(v)
        });
        settled.unwrap_or_else(|| panic!("still {:?}", self.view().phase))
    }

    pub fn open(&self, session: Option<u64>, size: CellSize) -> Screen<'_> {
        let pane = self.app.open_pane(self.host.clone(), session, size, None).unwrap();
        Screen::of(self, pane)
    }
}

pub struct Screen<'a> {
    pub phone: &'a Phone,
    pub pane: Arc<Pane>,
    painter: Painter,
    last: Option<Picture>,
}

impl<'a> Screen<'a> {
    pub fn of(phone: &'a Phone, pane: Arc<Pane>) -> Self {
        Screen { phone, pane, painter: Painter::default(), last: None }
    }

    pub fn draw(&mut self) -> &Picture {
        let mut buf = vec![0; 1 << 12];
        let n = loop {
            match self.pane.frame(&mut buf, false) {
                Ok(n) => break n,
                Err(n) => buf.resize(n, 0),
            }
        };
        self.last.insert(self.painter.paint(&buf[..n]))
    }

    /// Draw until the screen has `what` as a line of its own.
    pub fn until(&mut self, what: &str) {
        self.until_within(what, Duration::from_secs(10));
    }

    pub fn until_within(&mut self, what: &str, limit: Duration) {
        let os = self.phone.os.clone();
        let seen = os.wait_for(limit, || self.draw().text.iter().any(|l| l == what).then_some(()));
        assert!(seen.is_some(), "no {what:?} in\n{}", self.draw().text.join("\n"));
    }

    pub fn run(&self, line: &str) {
        self.pane.text(0, line.to_string());
        self.pane.bar(KeyAction::Key { key: "enter".into() }, false);
    }

    pub fn link(&self) -> PaneLink {
        self.pane.view().link
    }

    pub fn wait_link(&self, limit: Duration, want: &PaneLink) {
        let reached = self.phone.os.wait_for(limit, || (self.link() == *want).then_some(()));
        assert!(reached.is_some(), "{:?} instead of {want:?}", self.link());
    }
}

pub fn quiet() -> RwLockReadGuard<'static, ()> {
    HOST.read()
}

/// Puts the network back in order also when the test fails.
pub struct Upset(#[expect(dead_code)] pub RwLockWriteGuard<'static, ()>);

impl Drop for Upset {
    fn drop(&mut self) {
        testhost("ok");
    }
}
