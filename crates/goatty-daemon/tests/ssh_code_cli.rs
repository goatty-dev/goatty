//! `goattyd ssh-code` from the outside. Always with `--address`, so it never
//! asks the user's Tailscale, and against a pretend SSH server.

use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Output};

use goatty_net::ssh_code::SshCode;

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f root@desk\n";

fn ssh_code(args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("key.pub"), KEY).unwrap();
    Command::new(env!("CARGO_BIN_EXE_goattyd"))
        .arg("ssh-code")
        .args(args)
        .current_dir(dir.path())
        // No daemon is needed, and none is started.
        .env("GOATTY_SOCKET", dir.path().join("none.sock"))
        .env("HOME", dir.path())
        .env_remove("RUST_LOG")
        .output()
        .unwrap()
}

/// The port of something that greets like sshd.
fn sshd() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let _ = s.and_then(|mut s| s.write_all(b"SSH-2.0-pretend\r\n"));
        }
    });
    port
}

#[test]
fn prints_just_the_code_on_stdout() {
    let port = sshd();
    let args = ["--address", "desk.example.org", "--address", "192.168.1.20", "--port", &port, "--user", "alex", "--host-key", "key.pub"];
    let out = ssh_code(&args);
    let (code, about) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap());
    assert!(out.status.success(), "{about}");
    assert_eq!(code.lines().count(), 1, "{code}");
    let c = SshCode::decode(&code).unwrap();
    assert_eq!(c.addrs, ["desk.example.org", "192.168.1.20"]);
    assert_eq!((c.port.to_string(), c.user.as_str(), c.fingerprints.len()), (port.clone(), "alex", 1));
    assert!(about.contains("alex@") && about.contains("--qr") && !about.contains('⚠'), "{about}");

    let out = ssh_code(&[&args[..], &["--qr"]].concat());
    let drawn = String::from_utf8(out.stdout).unwrap();
    assert_eq!(SshCode::find(&drawn).map(|c| SshCode::decode(&c).unwrap()), Some(c));
    assert!(drawn.contains('▀') && drawn.contains("\x1b[38;5;16;48;5;231m"), "{drawn}");
}

#[test]
fn says_what_is_wrong() {
    let ok = ["--address", "desk", "--user", "alex", "--host-key", "key.pub"];
    // A port nothing listens on: maybe a forwarded one, so a warning.
    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let out = ssh_code(&[&ok[..], &["--port", &free]].concat());
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("no SSH server answers on port {free}")));

    let port = sshd();
    for (args, says) in [
        (vec!["--address", "desk:22"], "--port"),
        (vec!["--address=-oProxyCommand=x"], "host name or IP"),
        (vec!["--address", "desk", "--public", "home.example.org"], "cannot be used with"),
        (vec!["--address", "desk", "--user", "alex", "--port", &port, "--host-key", "missing.pub"], "missing.pub"),
        (vec!["--address", "desk", "--user=-x", "--port", &port, "--host-key", "key.pub"], "user"),
        (vec!["--port", "0"], "port"),
    ] {
        let out = ssh_code(&args);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && out.stdout.is_empty() && err.contains(says), "{args:?}: {err}");
    }
}
