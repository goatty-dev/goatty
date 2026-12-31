//! SSH host keys, to tell that two addresses are the same computer: the ones
//! `known_hosts` has for an address and the ones servers show. Both come from
//! OpenSSH's own tools (which read hashed `known_hosts` entries too) and block.

use std::collections::HashMap;
use std::process::{Command, Stdio};

use crate::transport::ssh_tool;

/// The host keys the user's `known_hosts` has for `address` (port 22), as
/// `kind base64`.
pub fn known(address: &str) -> Vec<String> {
    let mut c = Command::new(ssh_tool("ssh-keygen"));
    c.args(["-F", address]);
    parse(&run(c)).into_iter().map(|(_, key)| key).collect()
}

/// The host keys the SSH servers at `addresses` (port 22) show, by address.
/// Servers that don't answer within a few seconds are left out.
pub fn scan(addresses: &[&str]) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    if addresses.is_empty() {
        return out;
    }
    let mut c = Command::new(ssh_tool("ssh-keyscan"));
    c.args(["-T", "3", "--"]).args(addresses);
    for (address, key) in parse(&run(c)) {
        out.entry(address).or_default().push(key);
    }
    out
}

fn run(mut c: Command) -> String {
    goatty_proto::process::hide_console(&mut c);
    match c.stdin(Stdio::null()).stderr(Stdio::null()).output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Err(e) => {
            log::debug!("couldn't run {}: {e}", c.get_program().display());
            String::new()
        }
    }
}

/// `known_hosts` lines: `address kind base64 [comment]`. Comments and marked
/// lines (`@revoked`, `@cert-authority`) don't name a host's key.
fn parse(text: &str) -> Vec<(String, String)> {
    let line = |l: &str| {
        let mut words = l.split_whitespace();
        let (address, kind, key) = (words.next()?, words.next()?, words.next()?);
        Some((address.to_owned(), format!("{kind} {key}")))
    };
    text.lines().filter(|l| !l.starts_with(['#', '@'])).filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_ssh_tools_print() {
        let text = "# Host 10.0.0.5 found: line 3\n\
                    |1|c2FsdA==|aGFzaA== ssh-ed25519 AAAAkey1 me@box\n\
                    @revoked 10.0.0.5 ssh-rsa AAAAbad\n\
                    # 10.0.0.5:22 SSH-2.0-Tailscale\n\
                    10.0.0.5 ssh-rsa AAAAkey2\n\
                    broken\n";
        let keys: Vec<_> = parse(text).into_iter().map(|(_, k)| k).collect();
        assert_eq!(keys, ["ssh-ed25519 AAAAkey1", "ssh-rsa AAAAkey2"]);
    }
}
