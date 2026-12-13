//! `goatty-plugin`: tools for plugin authors and registry maintainers.
//! `showcase check|preview|capture` work on `plugins/<id>/showcase.toml`.
//! Installing plugins is `goattyd plugin …` (or the settings window).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use goatty_plugin::{bundle, index, manifest, permissions, powershell, schema, showcase, sign, snippets, zsh};
use style::{bold, dim, error, good, label, literal, warn};

#[derive(Parser)]
#[command(name = "goatty-plugin", version, about = "Build, check and publish goatty plugins", styles = style::clap())]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a new plugin in DIR (default: ./ID).
    New { id: String, dir: Option<PathBuf> },
    /// Check a plugin directory (default: .); exit status 1 on problems.
    Validate { dir: Option<PathBuf> },
    /// Print the shell code and config files goatty would generate.
    Render {
        dir: Option<PathBuf>,
        /// A setting value: KEY=VALUE (repeatable).
        #[arg(long = "set", value_name = "KEY=VALUE")]
        set: Vec<String>,
        /// Target shell (`zsh` or `powershell`).
        #[arg(long, default_value = "zsh")]
        shell: String,
    },
    /// Print the sha256 and size of downloads (URLs) or files, for [[package.asset]].
    Hash {
        #[arg(required = true)]
        sources: Vec<String>,
    },
    /// Download every asset of the plugin(s) and check sha256 and size (DIRs default: .).
    CheckDownloads { dirs: Vec<PathBuf> },
    /// Registry maintenance.
    #[command(subcommand)]
    Index(IndexCmd),
    /// How galleries show a plugin: plugins/<id>/showcase.toml.
    #[command(subcommand)]
    Showcase(ShowcaseCmd),
    /// Create a signing key (secret, mode 0600) and print its public key.
    Keygen { file: PathBuf },
}

#[derive(Subcommand)]
enum IndexCmd {
    /// Validate every plugin and write index.json (default DIR: .).
    Build { dir: Option<PathBuf> },
    /// Sign index.json with a key listed in registry.toml.
    Sign {
        dir: Option<PathBuf>,
        #[arg(long)]
        key: PathBuf,
    },
    /// Check the signature (by one of --trust, default registry.toml's keys) and every file.
    Verify {
        dir: Option<PathBuf>,
        /// Public key (hex) to trust (repeatable).
        #[arg(long = "trust")]
        trust: Vec<String>,
    },
    /// Exit status 1 when index.json doesn't match the plugin directories.
    Check { dir: Option<PathBuf> },
}

#[derive(Subcommand)]
enum ShowcaseCmd {
    /// Check showcase.toml files; exit status 1 on problems.
    Check {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Print the examples with their colors, the way galleries show them.
    Preview { file: PathBuf },
    /// Run a command on a terminal and print its colored output as a
    /// ready-to-paste [[example]], trimmed to the limits.
    Capture {
        /// What the example shows as typed (default: the command).
        #[arg(long = "type", value_name = "TEXT")]
        typed: Option<String>,
        /// What it does, in a few plain words.
        #[arg(long)]
        does: Option<String>,
        /// Terminal width the command sees.
        #[arg(long, default_value_t = 80)]
        columns: u16,
        /// Stop the command after this many seconds (an interactive program never ends).
        #[arg(long, default_value_t = 10)]
        timeout: u64,
        /// The command and its arguments.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

/// The palette of `goatty_config::cli_style` (cargo's): this binary depends on
/// no other goatty crate, so it keeps its own copy. Reports print through
/// `anstream`, which drops the colors when piped; what's made to be pasted or
/// redirected (`render`, `hash`, `capture`, `preview`) stays on `std`.
mod style {
    use anstyle::{AnsiColor, Color, Style};
    use std::fmt;

    const fn fg(c: AnsiColor) -> Style {
        Style::new().fg_color(Some(Color::Ansi(c)))
    }
    const HEADING: Style = fg(AnsiColor::Green).bold();
    const LITERAL: Style = fg(AnsiColor::Cyan).bold();

    pub fn clap() -> clap::builder::Styles {
        clap::builder::Styles::styled()
            .header(HEADING)
            .usage(HEADING)
            .literal(LITERAL)
            .placeholder(fg(AnsiColor::Cyan))
            .error(fg(AnsiColor::Red).bold())
            .valid(fg(AnsiColor::Green).bold())
            .invalid(fg(AnsiColor::Yellow).bold())
            .context(Style::new().dimmed())
    }

    pub struct Paint<T>(Style, T);
    impl<T: fmt::Display> fmt::Display for Paint<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{}{}{:#}", self.0, self.1, self.0)
        }
    }
    pub fn literal<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(LITERAL, t)
    }
    pub fn good<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(fg(AnsiColor::Green).bold(), t)
    }
    pub fn warn<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(fg(AnsiColor::Yellow).bold(), t)
    }
    pub fn error<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(fg(AnsiColor::Red).bold(), t)
    }
    pub fn dim<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(Style::new().dimmed(), t)
    }
    pub fn bold<T: fmt::Display>(t: T) -> Paint<T> {
        Paint(Style::new().bold(), t)
    }
    /// A report's left column, padded before it is styled.
    pub fn label(text: &str) -> Paint<String> {
        Paint(Style::new().bold(), format!("{text:<10}"))
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            anstream::eprintln!("{}: {e:#}", error("error"));
            ExitCode::FAILURE
        }
    }
}

fn dir_or_cwd(d: Option<PathBuf>) -> PathBuf {
    d.unwrap_or_else(|| PathBuf::from("."))
}

fn run(cli: Cli) -> Result<bool> {
    match cli.cmd {
        Cmd::New { id, dir } => new(&id, &dir.unwrap_or_else(|| PathBuf::from(&id))).map(|()| true),
        Cmd::Validate { dir } => validate(&dir_or_cwd(dir)),
        Cmd::Render { dir, set, shell } => render(&dir_or_cwd(dir), &set, &shell).map(|()| true),
        Cmd::Hash { sources } => hash(&sources).map(|()| true),
        Cmd::CheckDownloads { dirs } => check_downloads(&if dirs.is_empty() { vec![PathBuf::from(".")] } else { dirs }),
        Cmd::Keygen { file } => {
            let public = sign::keygen_file(&file)?;
            anstream::println!(
                "{} to {} (mode 0600). {}",
                good("Secret key written"),
                file.display(),
                warn("Keep it offline; never commit it.")
            );
            anstream::println!("{} {}", bold("public key:"), literal(&public));
            anstream::println!(
                "{}",
                dim("Add the public key to registry.toml's keys, and to the clients that should trust this registry.")
            );
            Ok(true)
        }
        Cmd::Showcase(cmd) => match cmd {
            ShowcaseCmd::Check { files } => {
                let mut ok = true;
                for f in &files {
                    ok &= check_showcase(f);
                }
                Ok(ok)
            }
            ShowcaseCmd::Preview { file } => preview(&file),
            ShowcaseCmd::Capture { typed, does, columns, timeout, command } => {
                capture(&command, typed, does, columns, timeout).map(|()| true)
            }
        },
        Cmd::Index(cmd) => match cmd {
            IndexCmd::Build { dir } => {
                let dir = dir_or_cwd(dir);
                let idx = index::build(&dir)?;
                let versions: usize = idx.plugins.values().map(|e| e.versions.len()).sum();
                std::fs::write(dir.join(index::INDEX), idx.to_bytes())?;
                anstream::println!(
                    "{}: {} plugins, {versions} versions, sequence {}, {}",
                    bold("index.json"),
                    idx.plugins.len(),
                    idx.sequence,
                    expiry(&idx)
                );
                anstream::println!("Sign it next: {}", literal("goatty-plugin index sign --key <secret key file>"));
                Ok(true)
            }
            IndexCmd::Sign { dir, key } => {
                let dir = dir_or_cwd(dir);
                let key = sign::load_secret(&key)?;
                if !index::is_current(&dir)? {
                    bail!("index.json is out of date: run `goatty-plugin index build` first");
                }
                let sig = index::sign_dir(&dir, &key)?;
                anstream::println!("{} index.json with {}", good("Signed"), literal(&sig.key));
                Ok(true)
            }
            IndexCmd::Verify { dir, trust } => {
                let dir = dir_or_cwd(dir);
                let trusted = if trust.is_empty() { index::read_meta(&dir)?.keys } else { trust };
                let idx = index::verify_snapshot(&dir, &trusted, 0)?;
                anstream::println!(
                    "{}: {}, {} plugins, every file matches (sequence {}, {})",
                    bold("index.json"),
                    good("signature ok"),
                    idx.plugins.len(),
                    idx.sequence,
                    expiry(&idx)
                );
                Ok(true)
            }
            IndexCmd::Check { dir } => {
                let dir = dir_or_cwd(dir);
                let current = index::is_current(&dir)?;
                let committed: Option<index::Index> =
                    std::fs::read(dir.join(index::INDEX)).ok().and_then(|b| serde_json::from_slice(&b).ok());
                if current {
                    anstream::println!("{} is {}", bold("index.json"), good("current"));
                } else if let Some(c) = committed.filter(|c| index::build(&dir).is_ok_and(|b| b.plugins == c.plugins)) {
                    let why = if c.expires.is_some() { expiry(&c) } else { "it has no expiry yet".into() };
                    anstream::println!(
                        "{} is {} ({why}): run {} and sign it",
                        bold("index.json"),
                        warn("due for renewal"),
                        literal("goatty-plugin index build")
                    );
                } else {
                    anstream::println!(
                        "{} {}: run {} and sign it",
                        bold("index.json"),
                        error("doesn't match the plugins"),
                        literal("goatty-plugin index build")
                    );
                }
                Ok(current)
            }
        },
    }
}

/// Check one showcase file, printing its problems.
fn check_showcase(file: &Path) -> bool {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => {
            anstream::println!("{}: {}", bold(file.display()), error(e));
            return false;
        }
    };
    match showcase::check(&text) {
        Ok(s) => {
            let n = s.examples.len();
            anstream::println!(
                "{}: {} {}",
                bold(file.display()),
                good("valid"),
                dim(format!("({}, {n} example{})", showcase::group_label(Some(&s.group)), if n == 1 { "" } else { "s" }))
            );
            true
        }
        Err(problems) => {
            for p in problems {
                anstream::println!("{}: {} {p}", bold(file.display()), error("problem:"));
            }
            false
        }
    }
}

/// Print the examples with ANSI colors: prompt and command (or keys), the
/// `# does` comment, then the output.
fn preview(file: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    let (s, problems) = match showcase::check(&text) {
        Ok(s) => (s, Vec::new()),
        Err(p) => (showcase::parse(&text).map_err(anyhow::Error::msg)?, p),
    };
    let dim = "\x1b[2m";
    let reset = "\x1b[0m";
    println!("{dim}── {} ──{reset}", showcase::group_label(Some(&s.group)));
    for e in &s.examples {
        println!();
        let mut line = String::from("\x1b[32m❯\x1b[0m ");
        match (&e.typed, &e.keys) {
            (Some(t), _) if e.fails => line.push_str(&format!("\x1b[31m{t}{reset}")),
            (Some(t), _) => line.push_str(t),
            (None, Some(k)) => line.push_str(&format!("{dim}press{reset} \x1b[1m{k}{reset}")),
            (None, None) => {}
        }
        if let Some(d) = &e.does {
            line.push_str(&format!("  {dim}# {d}{reset}"));
        }
        println!("{line}");
        if e.output.is_some() {
            println!("{}", showcase::to_ansi(&e.output_lines()));
        }
    }
    for p in &problems {
        anstream::eprintln!("{} {p}", error("problem:"));
    }
    Ok(problems.is_empty())
}

/// Run `command` on a terminal `columns` wide, then print its output as an
/// `[[example]]`.
fn capture(command: &[String], typed: Option<String>, does: Option<String>, columns: u16, timeout: u64) -> Result<()> {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::Read;

    let (program, args) = command.split_first().context("no command")?;
    let pair = native_pty_system().openpty(PtySize { rows: 50, cols: columns, pixel_width: 0, pixel_height: 0 }).context("openpty")?;
    let mut b = CommandBuilder::new(program);
    b.args(args);
    b.cwd(std::env::current_dir()?);
    b.env("TERM", "xterm-256color");
    b.env("COLORTERM", "truecolor");
    b.env("COLUMNS", columns.to_string());
    b.env("CLICOLOR", "1");
    b.env_remove("NO_COLOR");
    // English dates and messages, whatever this machine uses: galleries are in English.
    b.env("LC_ALL", if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" });
    let mut child = pair.slave.spawn_command(b).with_context(|| format!("run {program}"))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        // Linux reports EIO once the program has exited: the end.
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let _ = tx.send(out);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let mut timed_out = false;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // The reader ends when the terminal closes.
    drop(pair.master);
    let bytes = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
    if timed_out {
        anstream::eprintln!("{} stopped {program} after {timeout} s (an interactive program shows nothing useful here)", dim("note:"));
    }

    let (lines, trimmed) = showcase::trim(showcase::from_ansi(&bytes));
    if trimmed.lines > 0 {
        anstream::eprintln!("{} kept the first {} lines; {} more were cut", dim("note:"), showcase::MAX_OUTPUT_LINES, trimmed.lines);
    }
    if trimmed.cut > 0 {
        anstream::eprintln!("{} {} line(s) cut at {} columns", dim("note:"), trimmed.cut, showcase::MAX_OUTPUT_COLUMNS);
    }
    let output = showcase::to_markup(&lines);
    for (what, value) in personal_data() {
        if output.contains(&value) {
            anstream::eprintln!(
                "{} the output contains your {what} ({value}); replace it before you commit (REVIEW.md: no personal data)",
                warn("warning:")
            );
        }
    }
    let typed = typed.unwrap_or_else(|| command.iter().map(|a| shell_word(a)).collect::<Vec<_>>().join(" "));
    let example = showcase::Example { typed: Some(typed), does, output: (!lines.is_empty()).then_some(output), ..Default::default() };
    print!("{}", showcase::example_toml(&example));
    let problems = showcase::validate(&showcase::Showcase { group: showcase::GROUPS[0].0.into(), examples: vec![example] });
    for p in problems {
        anstream::eprintln!("{} {p}", error("problem:"));
    }
    Ok(())
}

/// Things about this machine that don't belong in a showcase.
fn personal_data() -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for (what, var) in [("home directory", "HOME"), ("user name", "USER"), ("user name", "USERNAME")] {
        if let Ok(v) = std::env::var(var)
            && v.len() >= 3
        {
            out.push((what, v));
        }
    }
    let host = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok());
    if let Some(h) = host.map(|h| h.trim().to_owned()).filter(|h| h.len() >= 3) {
        out.push(("host name", h));
    }
    out
}

/// `a` as one shell word, quoted only when it needs to be.
fn shell_word(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_alphanumeric() || "-_./=:,+@%^".contains(c)) {
        a.to_owned()
    } else {
        format!("'{}'", a.replace('\'', "'\\''"))
    }
}

/// "expires in N days" (or "expired N days ago", "never expires").
fn expiry(idx: &index::Index) -> String {
    let Some(expires) = idx.expires else { return "never expires".into() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    const DAY: u64 = 24 * 60 * 60;
    if idx.expired(now) {
        format!("expired {} days ago", (now - expires) / DAY)
    } else {
        format!("expires in {} days", (expires - now) / DAY)
    }
}

fn validate(dir: &Path) -> Result<bool> {
    let m = match manifest::load_dir(dir) {
        Ok(m) => m,
        Err(e) => {
            anstream::println!("{} {e:#}", error("problem:"));
            return Ok(false);
        }
    };
    // plugins/<id>/<version>/: the plugin's showcase sits next to it.
    let sibling = std::fs::canonicalize(dir).ok().and_then(|d| d.parent().map(|p| p.join(showcase::FILE)));
    if let Some(file) = sibling.filter(|f| f.is_file())
        && !check_showcase(&file)
    {
        return Ok(false);
    }
    let files = bundle::list_files(dir)?;
    anstream::println!("{} {} {}: {}", bold(&m.name), m.version, dim(format!("({})", m.id)), good("valid"));
    anstream::println!("  {}  {}", label("files"), files.keys().cloned().collect::<Vec<_>>().join(", "));
    for p in &m.packages {
        let targets: Vec<&str> = p.assets.iter().map(|a| a.target.as_str()).collect();
        anstream::println!("  {}  {} {} → {} ({})", label("package"), p.id, p.version, p.bin.join(", "), targets.join(", "));
    }
    anstream::println!("  {}  {}", label("settings"), m.settings.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", "));
    for g in permissions::describe(&m) {
        let reason = if g.reason.is_empty() { String::new() } else { format!(": {}", g.reason) };
        anstream::println!("  {}  {}{reason}", label("permission"), warn(g.permission.key()));
        if !g.details.is_empty() {
            anstream::println!("              {}", dim(g.details.join(", ")));
        }
    }
    for sn in &m.snippets {
        anstream::println!("  {}  {} [{}]: {}", label("snippet"), sn.title, sn.safety().key(), sn.line);
    }
    for e in &m.expansions {
        anstream::println!("  {}  {} → {}", label("expansion"), e.say, e.to);
    }
    let target = goatty_plugin::current_target();
    if let Err(why) = m.compatible(goatty_plugin::GOATTY_VERSION, &target) {
        anstream::println!("  {}  not installable on this machine ({target}): {why}", warn(format!("{:<10}", "note")));
    }
    for s in m.settings.iter().filter(|s| s.help.trim().is_empty()) {
        anstream::println!(
            "  {}  setting {:?} has no help text: explain what it does in plain words",
            dim(format!("{:<10}", "hint")),
            s.id
        );
    }
    for s in m.snippets.iter().filter(|s| s.description.trim().is_empty()) {
        anstream::println!(
            "  {}  snippet {:?} has no description: say in plain words what happens when it runs",
            dim(format!("{:<10}", "hint")),
            s.id
        );
    }
    for s in m.snippets.iter().filter(|s| s.safety.is_none()) {
        anstream::println!(
            "  {}  snippet {:?} doesn't say its safety; goatty guesses {:?}",
            dim(format!("{:<10}", "hint")),
            s.id,
            s.safety().key()
        );
    }
    Ok(true)
}

fn render(dir: &Path, set: &[String], shell: &str) -> Result<()> {
    // What a host with that managed shell uses (`os`/`shells` limits).
    let host = manifest::Platform::host();
    let platform = match shell {
        "zsh" => manifest::Platform { os: if host.os == "windows" { "linux".into() } else { host.os }, shell: "zsh" },
        "powershell" | "pwsh" => manifest::Platform { os: "windows".into(), shell: "powershell" },
        other => bail!("unknown shell {other:?}: use `zsh` or `powershell`"),
    };
    let full = manifest::load_dir(dir)?;
    let m = full.for_platform(&platform);
    anstream::eprintln!("{} as a {} host with {} uses it", dim("note:"), platform.os, platform.shell);
    let mut stored = BTreeMap::new();
    for kv in set {
        let (k, v) = kv.split_once('=').with_context(|| format!("{kv:?}: use KEY=VALUE"))?;
        let s = match (m.setting(k), full.setting(k)) {
            (Some(s), _) => s,
            (None, Some(_)) => bail!("setting {k:?} isn't used on {} with {}", platform.os, platform.shell),
            (None, None) => bail!("no setting {k:?}"),
        };
        stored.insert(k.to_owned(), schema::parse_input(s, v).map_err(anyhow::Error::msg)?);
    }
    let (values, issues) = schema::resolve(&m, &stored);
    for (k, msg) in issues {
        anstream::eprintln!("{} {k}: {msg}", warn("warning:"));
    }
    match shell {
        "zsh" => {
            let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
            let r = zsh::render(
                &m,
                &values,
                &zsh::Ctx {
                    dir: format!("$_goatty_dir/plugins/{}", m.id),
                    home: home.as_deref(),
                    label: format!("{} {}", m.id, m.version),
                    feature: zsh::feature(&m.id),
                    packages: "$_goatty_pkgs".into(),
                },
            );
            println!("### plugins-early.zsh (before compinit)\n{}", if r.early.is_empty() { "(nothing)\n" } else { &r.early });
            println!("### {} (load = \"{}\")\n{}", r.load.file(), r.load.key(), r.main);
            for (name, contents) in &r.files {
                println!("### plugins/{}/{name}\n{contents}", m.id);
            }
        }
        "powershell" | "pwsh" => {
            let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok();
            let r = powershell::render(
                &m,
                &values,
                &powershell::Ctx {
                    dir: format!("(Join-Path $_goatty_dir {})", powershell::quote(&format!("plugins/{}", m.id))),
                    home: home.as_deref(),
                    label: format!("{} {}", m.id, m.version),
                    feature: zsh::feature(&m.id),
                    packages: "$_goatty_packages".into(),
                },
            );
            println!("### plugins-early.ps1\n{}", if r.early.is_empty() { "(nothing)\n" } else { &r.early });
            println!("### {} (load = \"{}\")\n{}", r.load.ps_file(), r.load.key(), r.main);
            for (name, contents) in &r.files {
                println!("### plugins/{}/{name}\n{contents}", m.id);
            }
        }
        other => bail!("unknown shell {other:?}: use `zsh` or `powershell`"),
    }
    if !m.snippets.is_empty() {
        println!("### snippets (what the picker inserts, with each input's default or ‹label›)");
        for sn in &m.snippets {
            let values: snippets::Answers = sn.inputs.iter().filter_map(|i| i.default.clone().map(|d| (i.id.clone(), d))).collect();
            let shown: String = sn.preview(&values, None).iter().map(snippets::Seg::text).collect();
            println!("{}: {shown}", sn.title);
        }
        println!();
    }
    if !m.expansions.is_empty() {
        let rules: Vec<snippets::Compiled> = m.expansions.iter().filter_map(|e| snippets::compile(e).ok()).collect();
        if matches!(shell, "powershell" | "pwsh") {
            println!("### expansions.ps1\n{}", snippets::render_table_powershell(&rules));
        } else {
            println!("### expansions.zsh\n{}", snippets::render_table(&rules));
        }
    }
    Ok(())
}

fn hash(sources: &[String]) -> Result<()> {
    let cache = std::env::temp_dir().join(format!("goatty-plugin-{}", std::process::id()));
    for src in sources {
        let bytes = if src.starts_with("https://") {
            goatty_plugin::fetch::download(src, &cache)?
        } else {
            std::fs::read(src).with_context(|| format!("read {src}"))?
        };
        println!("{src}\n  sha256 = \"{}\"\n  size = {}", bundle::sha256_hex(&bytes), bytes.len());
        if let Some(format) = manifest::AssetFormat::from_url(src) {
            if format != manifest::AssetFormat::TarGz {
                println!("  format = \"{}\"", format.name());
            }
            for path in goatty_plugin::archive::executables(format, &bytes, 10)? {
                println!("  executable in archive: {path}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&cache);
    Ok(())
}

fn check_downloads(dirs: &[PathBuf]) -> Result<bool> {
    let cache = std::env::temp_dir().join(format!("goatty-plugin-{}", std::process::id()));
    let mut ok = true;
    for dir in dirs {
        let m = manifest::load_dir(dir)?;
        for p in &m.packages {
            for a in &p.assets {
                let result = goatty_plugin::fetch::download(&a.url, &cache).and_then(|bytes| {
                    let sha = bundle::sha256_hex(&bytes);
                    if sha != a.sha256 {
                        bail!("sha256 is {sha}, the manifest says {}", a.sha256);
                    }
                    if bytes.len() as u64 != a.size {
                        bail!("size is {}, the manifest says {}", bytes.len(), a.size);
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => anstream::println!("{}    {} {} {}", good("ok"), m.id, a.target, dim(&a.url)),
                    Err(e) => {
                        ok = false;
                        anstream::println!("{}  {} {} {}: {e:#}", error("FAIL"), m.id, a.target, dim(&a.url));
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&cache);
    Ok(ok)
}

fn new(id: &str, dir: &Path) -> Result<()> {
    if !manifest::is_id(id) {
        bail!("{id:?}: use 2–40 lowercase letters, digits and '-', starting with a letter");
    }
    if dir.join(manifest::FILE).exists() {
        bail!("{} already has a plugin.toml", dir.display());
    }
    std::fs::create_dir_all(dir)?;
    let text = SKELETON.replace("{{id}}", id);
    std::fs::write(dir.join(manifest::FILE), text)?;
    anstream::println!("{} {}", good("Created"), bold(dir.join(manifest::FILE).display()));
    anstream::println!(
        "Next: fill in [[package.asset]] with {}, then {}",
        literal("goatty-plugin hash <url>"),
        literal(format!("goatty-plugin validate {}", dir.display()))
    );
    anstream::println!(
        "{}",
        dim("The template repository has a complete, commented example: https://github.com/goatty-dev/goatty-plugin-template")
    );
    Ok(())
}

const SKELETON: &str = r#"# A goatty plugin. Format: https://github.com/goatty-dev/goatty/blob/main/docs/plugins.md
schema = 1
id = "{{id}}"
name = "{{id}}"
version = "0.1.0"
summary = "One line: what the tool does"
description = """
A few sentences for the details view: what the tool is, and why someone would want it.
"""
publisher = "your-github-name"
homepage = "https://example.com"
license = "MIT"
keywords = []

# The program goatty downloads into its own directory (never system-wide).
[[package]]
id = "{{id}}"
version = "1.0.0"
bin = ["{{id}}"]

[[package.asset]]
target = "x86_64-linux"
url = "https://github.com/OWNER/REPO/releases/download/v1.0.0/{{id}}-x86_64-unknown-linux-musl.tar.gz"
sha256 = "run: goatty-plugin hash <url>"
size = 0
root = ""

# A setting shown in goatty's settings window. Explain it in plain words.
[[setting]]
id = "example"
label = "Example option"
help = "What this changes, for someone who has never used the tool."
type = "bool"
default = true
arg = "--example"

[[alias]]
name = "{{id}}"
command = "{{id}}"
args = ["{args}"]
description = "Runs {{id}} with the options chosen in goatty's settings"

[permissions]
binaries = "{{id}} is a program: goatty downloads it from the project's GitHub releases."
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn skeleton_parses_once_filled_in() {
        let filled =
            SKELETON.replace("{{id}}", "demo").replace("run: goatty-plugin hash <url>", &"a".repeat(64)).replace("size = 0", "size = 1");
        manifest::parse(&filled, None).unwrap();
    }
}
