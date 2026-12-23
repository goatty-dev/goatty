//! Reading hosts out of an OpenSSH client configuration (`~/.ssh/config`).
//!
//! Only what the app can use, and what it can't is said ([`ConfigHost::ignored`],
//! [`Config::skipped`]): a host that silently connects another way than on the
//! computer would be worse than none.

/// The hosts of a configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// In the file's order. Patterns (`Host *.corp`) aren't hosts, but what
    /// they say is in the hosts they match.
    pub hosts: Vec<ConfigHost>,
    pub skipped: Vec<Skipped>,
}

/// Parts of the file that aren't read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// Other files, which aren't here.
    Include(String),
    /// Conditions that only make sense on that computer.
    Match(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigHost {
    /// What one types after `ssh`.
    pub alias: String,
    pub address: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    /// Jump hosts in order, each an alias or `user@host:port`.
    pub jumps: Vec<String>,
    /// Paths on that computer: the names tell which key is meant.
    pub identity_files: Vec<String>,
    pub certificate_files: Vec<String>,
    /// Runs instead of the shell.
    pub command: Option<String>,
    pub forward_agent: bool,
    /// Options that change how the host is reached and that the app can't
    /// follow, `ProxyCommand` for example.
    pub ignored: Vec<String>,
}

/// More is no configuration somebody wrote.
const MAX_SIZE: usize = 1 << 20;
const MAX_HOSTS: usize = 2000;

struct Block {
    /// `None`: it never applies.
    patterns: Option<Vec<String>>,
    options: Vec<(String, Vec<String>)>,
}

impl Block {
    fn applies(&self, alias: &str) -> bool {
        self.patterns.as_ref().is_some_and(|p| matches(p, alias))
    }
}

/// `Host` patterns: one has to match, and none with a `!` in front may.
fn matches(patterns: &[String], name: &str) -> bool {
    let mut found = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(p) if wild(p, name) => return false,
            Some(_) => {}
            None => found |= wild(p, name),
        }
    }
    found
}

/// `*` and `?`, ignoring case.
pub(crate) fn wild(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < n.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            star = Some((si, sj + 1));
            i = si + 1;
            j = sj + 1;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Keyword and arguments: separated by blanks or one `=`, with quotes.
fn words(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let (key, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut args = Vec::new();
    let mut now: Option<String> = None;
    let mut quote = None;
    for c in rest.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                now.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => args.extend(now.take()),
            // A comment after the arguments.
            (None, '#') if now.is_none() => break,
            (_, c) => now.get_or_insert_default().push(c),
        }
    }
    args.extend(now);
    Some((key.to_ascii_lowercase(), args))
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_SIZE {
            return Err("This file is too large for an SSH configuration.".into());
        }
        let mut out = Self::default();
        // What comes before the first Host is for all.
        let mut blocks = vec![Block { patterns: Some(vec!["*".into()]), options: Vec::new() }];
        let mut aliases: Vec<String> = Vec::new();
        for (key, args) in text.trim_start_matches('\u{feff}').lines().filter_map(words) {
            match key.as_str() {
                "host" => {
                    for a in args.iter().filter(|a| !a.is_empty() && !a.contains(['*', '?', '!'])) {
                        if !aliases.iter().any(|b| b.eq_ignore_ascii_case(a)) && aliases.len() < MAX_HOSTS {
                            aliases.push(a.clone());
                        }
                    }
                    blocks.push(Block { patterns: Some(args), options: Vec::new() });
                }
                "match" => {
                    let patterns = match args.iter().map(|a| a.to_ascii_lowercase()).collect::<Vec<_>>().as_slice() {
                        [all] if all == "all" => Some(vec!["*".into()]),
                        [what, names] if what == "originalhost" => Some(names.split(',').map(String::from).collect()),
                        _ => {
                            out.skipped.push(Skipped::Match(args.join(" ")));
                            None
                        }
                    };
                    blocks.push(Block { patterns, options: Vec::new() });
                }
                "include" => out.skipped.extend(args.into_iter().map(Skipped::Include)),
                _ => blocks.last_mut().expect("starts with one").options.push((key, args)),
            }
        }
        out.hosts = aliases.into_iter().map(|a| host(a, &blocks)).collect();
        Ok(out)
    }
}

fn host(alias: String, blocks: &[Block]) -> ConfigHost {
    let options = || blocks.iter().filter(|b| b.applies(&alias)).flat_map(|b| &b.options);
    // The first one counts, as in ssh.
    let all = |key: &str| options().find(|(k, _)| k == key).map(|(_, v)| v);
    let one = |key: &str| all(key).and_then(|v| v.first()).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"));
    let files = |key: &str| {
        let mut out: Vec<String> = Vec::new();
        for f in options().filter(|(k, _)| k == key).filter_map(|(_, v)| v.first()) {
            if !f.eq_ignore_ascii_case("none") && !out.contains(f) {
                out.push(f.clone());
            }
        }
        out
    };
    let address = one("hostname").map_or_else(|| alias.clone(), |h| h.replace("%h", &alias).replace("%%", "%"));
    let mut ignored = Vec::new();
    let mut jumps = Vec::new();
    // Whichever comes first of the two counts.
    match options().find(|(k, _)| k == "proxyjump" || k == "proxycommand") {
        Some((k, v)) if k == "proxyjump" => {
            jumps = v
                .first()
                .filter(|j| !j.eq_ignore_ascii_case("none"))
                .map(|j| j.split(',').map(|j| j.trim().to_string()).filter(|j| !j.is_empty()).collect())
                .unwrap_or_default();
        }
        Some((_, v)) if !v.first().is_none_or(|c| c.eq_ignore_ascii_case("none")) => match jump_of(v) {
            Some(j) => jumps.push(j),
            None => ignored.push("ProxyCommand".into()),
        },
        _ => {}
    }
    if one("forwardagent").is_some_and(|v| !v.eq_ignore_ascii_case("yes") && !v.eq_ignore_ascii_case("no")) {
        ignored.push("ForwardAgent".into());
    }
    for (key, name) in [("pkcs11provider", "PKCS11Provider"), ("securitykeyprovider", "SecurityKeyProvider")] {
        if one(key).is_some() {
            ignored.push(name.into());
        }
    }
    ConfigHost {
        address,
        port: one("port").and_then(|p| p.parse().ok()).filter(|p| *p != 0),
        // Tokens like %r stand for something of that computer.
        user: one("user").filter(|u| !u.contains('%')).cloned(),
        jumps,
        identity_files: files("identityfile"),
        certificate_files: files("certificatefile"),
        command: all("remotecommand").map(|v| v.join(" ")).filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("none")),
        // A path means one certain agent of that computer, not every key here.
        forward_agent: one("forwardagent").is_some_and(|v| v.eq_ignore_ascii_case("yes")),
        ignored,
        alias,
    }
}

/// `ssh -W %h:%p jump`: how jump hosts were written before `ProxyJump`.
fn jump_of(command: &[String]) -> Option<String> {
    let mut words = command.iter().flat_map(|c| c.split_whitespace());
    let program = words.next()?;
    if program.rsplit(['/', '\\']).next()?.trim_end_matches(".exe") != "ssh" {
        return None;
    }
    let (mut through, mut port, mut user, mut target) = (false, None, None, None);
    while let Some(w) = words.next() {
        match w {
            "-W" => through = words.next()? == "%h:%p",
            "-p" => port = Some(words.next()?),
            "-l" => user = Some(words.next()?),
            "-q" | "-T" | "-x" | "-a" => {}
            // Anything else can change where it goes.
            w if w.starts_with('-') || target.is_some() => return None,
            w => target = Some(w),
        }
    }
    let target = target.filter(|t| through && !t.contains('%'))?;
    let user = user.map(|u| format!("{u}@")).unwrap_or_default();
    let port = port.map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{user}{target}{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
# A typical one.
Include ~/.orbstack/ssh/config
AddKeysToAgent yes

Host devbox dev
    HostName 192.168.1.20
    User leon
    IdentityFile ~/.ssh/id_ed25519
    IdentityFile ~/.ssh/work   # the second

host = "my nas"
    port=2222
    ForwardAgent yes
    RemoteCommand tmux new -A -s main

Host web-?? !web-99
    ProxyJump admin@bastion:2200,devbox
    User www

Host web-01
    HostName %h.example.org
    User nobody
Host web-99
Host old
    ProxyCommand ssh -q -W %h:%p -p 2022 gate
Host odd
    ProxyCommand nc -X 5 %h %p
Host direct
    ProxyJump none
Match host foo exec "test -f /x"
    User never
Match all
    Port 23
Host *
    User everyone
    ProxyJump last
"#;

    #[test]
    fn reads_a_file_as_ssh_does() {
        let c = Config::parse(&FILE.replace('\n', "\r\n")).unwrap();
        let names: Vec<&str> = c.hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["devbox", "dev", "my nas", "web-01", "web-99", "old", "odd", "direct"]);
        assert_eq!(c.skipped, [Skipped::Include("~/.orbstack/ssh/config".into()), Skipped::Match("host foo exec test -f /x".into())]);
        let h = |a: &str| c.hosts.iter().find(|h| h.alias == a).unwrap();
        let dev = h("dev");
        assert_eq!((dev.address.as_str(), dev.user.as_deref(), dev.port), ("192.168.1.20", Some("leon"), Some(23)));
        assert_eq!(dev.identity_files, ["~/.ssh/id_ed25519", "~/.ssh/work"]);
        assert_eq!(dev.jumps, ["last"]);
        let nas = h("my nas");
        assert_eq!((nas.port, nas.forward_agent, nas.command.as_deref()), (Some(2222), true, Some("tmux new -A -s main")));
        // The first value wins, also from a pattern further up.
        let web = h("web-01");
        assert_eq!((web.address.as_str(), web.user.as_deref()), ("web-01.example.org", Some("www")));
        assert_eq!(web.jumps, ["admin@bastion:2200", "devbox"]);
        assert_eq!(h("web-99").user.as_deref(), Some("everyone"));
        assert_eq!(h("old").jumps, ["gate:2022"]);
        assert_eq!((h("odd").jumps.len(), h("odd").ignored.as_slice()), (0, &["ProxyCommand".to_string()][..]));
        assert!(h("direct").jumps.is_empty());
    }

    #[test]
    fn patterns() {
        for (p, n, yes) in [
            ("*", "x", true),
            ("a*c", "abbc", true),
            ("a*c", "abcd", false),
            ("?", "", false),
            ("*.lan", "NAS.lan", true),
            ("a**", "a", true),
        ] {
            assert_eq!(wild(p, n), yes, "{p} {n}");
        }
        assert!(!matches(&["!x".into()], "y"), "only a negation matches nothing");
    }

    #[test]
    fn nonsense_is_harmless() {
        assert_eq!(Config::parse("\u{feff}\n===\nHost\nHost \"\nPort\n\0\u{1b}[31m").unwrap().hosts.len(), 0);
        assert!(Config::parse(&"x".repeat(MAX_SIZE + 1)).is_err());
    }
}
