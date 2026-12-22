//! Against a real sshd in a container: `testhost/run.sh up`, then
//! `cargo test -p goatty-ssh -- --ignored`.

use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use goatty_ssh::*;
use parking_lot::Mutex;

const PASSWORD: &str = "goatty-test";

fn script(args: &[&str]) {
    let run = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testhost/run.sh");
    assert!(Command::new(run).args(args).status().unwrap().success(), "run.sh {args:?}");
}

type Signer = Box<dyn Fn(&[u8]) -> Result<Vec<u8>, String> + Send + Sync>;

/// A user who answers from a list and remembers what they were asked.
#[derive(Default)]
struct User {
    trust: bool,
    credentials: Vec<Credential>,
    answers: Mutex<Vec<&'static str>>,
    remember: bool,
    questions: Mutex<Vec<Question>>,
    host_questions: Mutex<Vec<HostKeyQuestion>>,
    saved: Mutex<Vec<String>>,
    signer: Option<Signer>,
    signed: AtomicUsize,
    think: Duration,
}

impl Ask for User {
    fn credentials(&self, _: &Hop, _: bool) -> Vec<Credential> {
        self.credentials.clone()
    }
    fn host_key(&self, q: &HostKeyQuestion) -> bool {
        std::thread::sleep(self.think);
        self.host_questions.lock().push(q.clone());
        self.trust
    }
    fn answer(&self, q: &Question) -> Option<Reply> {
        self.questions.lock().push(q.clone());
        let mut answers = self.answers.lock();
        if answers.is_empty() {
            return None;
        }
        let answers = q.prompts.iter().map(|_| Zeroizing::new(answers.remove(0).to_string())).collect();
        Some(Reply { answers, remember: self.remember })
    }
    fn remember_password(&self, _: &Hop, password: &str) {
        self.saved.lock().push(password.into());
    }
    fn sign(&self, _: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        self.signed.fetch_add(1, Ordering::Relaxed);
        self.signer.as_ref().ok_or("no key")?(data)
    }
}

fn hop(user: &str, port: u16) -> Hop {
    Hop { id: format!("{user}:{port}"), host: "127.0.0.1".into(), port, user: user.into() }
}

struct Setup {
    user: Arc<User>,
    login: Login,
    keys: HostKeys,
    _dir: tempfile::TempDir,
}

fn setup(hops: Vec<Hop>, user: User) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = HostKeys::new(dir.path().join("known_hosts"));
    let user = Arc::new(user);
    Setup { login: Login::new(hops, user.clone(), keys.clone()), user, keys, _dir: dir }
}

fn trusting() -> User {
    User { trust: true, ..User::default() }
}

fn password() -> Credential {
    Credential::Password(Zeroizing::new(PASSWORD.into()))
}

fn output(login: &Login, command: &str) -> (String, String, Option<i32>) {
    let mut e = login.exec(command, true).unwrap();
    drop(e.stdin);
    let (mut out, mut err) = (String::new(), String::new());
    e.stdout.read_to_string(&mut out).unwrap();
    e.stderr.read_to_string(&mut err).unwrap();
    (out, err, e.control.wait(Duration::from_secs(5)))
}

#[test]
#[ignore = "needs testhost"]
fn password_login_and_commands() {
    let s = setup(vec![hop("dev", 2200)], User { answers: vec!["wrong", PASSWORD].into(), remember: true, ..trusting() });
    assert_eq!(output(&s.login, "echo out; echo err >&2; exit 3"), ("out\n".into(), "err\n".into(), Some(3)));
    assert_eq!(s.login.logged_in(), Some(LoggedIn { key: false, answers: true }));
    // Asked twice, the second time knowing that the first was wrong.
    let retries: Vec<bool> = s.user.questions.lock().iter().map(|q| q.retry).collect();
    assert_eq!(retries, [false, true]);
    assert_eq!(*s.user.saved.lock(), [PASSWORD]);
    // The host key was asked once and saved; the login is shared.
    assert_eq!(output(&s.login, "whoami").0, "dev\n");
    assert_eq!(s.user.host_questions.lock().len(), 1);
    assert_eq!(s.user.questions.lock().len(), 2);
    let q = s.user.host_questions.lock()[0].clone();
    assert_eq!(s.keys.list()[0].fingerprint, q.fingerprint);
    // A new login asks only for the password, and automatic ones never ask.
    s.login.reset();
    match s.login.exec("true", false) {
        Err(e @ Error::Denied { asked: false, .. }) => assert!(e.needs_user() && e.to_string().contains("Permission denied"), "{e}"),
        other => panic!("{:?}", other.err()),
    }
}

#[test]
#[ignore = "needs testhost"]
fn keyboard_interactive_uses_the_saved_password() {
    let s = setup(vec![hop("dev", 2201)], User { credentials: vec![password()], ..trusting() });
    assert_eq!(output(&s.login, "whoami").0, "dev\n");
    assert!(s.user.questions.lock().is_empty());
    // Without a saved one, the host's own prompt is shown.
    let s = setup(vec![hop("dev", 2201)], User { answers: vec!["nope", PASSWORD].into(), ..trusting() });
    assert_eq!(output(&s.login, "whoami").0, "dev\n");
    let q = s.user.questions.lock().clone();
    assert_eq!((q.len(), q[0].retry, q[1].retry, q[0].can_remember), (2, false, true, true), "{q:?}");
}

#[test]
#[ignore = "needs testhost"]
fn two_factors() {
    script(&["codes"]);
    let codes: [&'static str; 1] = ["10000001"];
    let s = setup(
        vec![hop("twofactor", 2200)],
        User { credentials: vec![password()], answers: codes.to_vec().into(), remember: true, ..trusting() },
    );
    assert_eq!(output(&s.login, "whoami").0, "twofactor\n");
    let q = s.user.questions.lock().clone();
    assert_eq!(q.len(), 1, "{q:?}");
    assert!(q[0].prompts[0].text.contains("Verification code") && !q[0].can_remember, "{q:?}");
    assert!(s.user.saved.lock().is_empty(), "a code must not be saved");
    assert_eq!(s.login.logged_in(), Some(LoggedIn { key: false, answers: true }));
}

#[test]
#[ignore = "needs testhost"]
fn keys_log_in() {
    let wrong = SoftwareKey::generate(KeyKind::Ed25519, "wrong").unwrap();
    for kind in [KeyKind::Ed25519, KeyKind::EcdsaP256] {
        let key = SoftwareKey::generate(kind, "test").unwrap();
        script(&["key", &key.info().public]);
        let credentials = vec![Credential::Key(wrong.clone()), Credential::Key(key)];
        let s = setup(vec![hop("keyonly", 2200)], User { credentials, ..trusting() });
        assert_eq!(s.login.logged_in(), None, "not yet");
        assert_eq!(output(&s.login, "whoami").0, "keyonly\n");
        assert_eq!(s.login.logged_in(), Some(LoggedIn { key: true, answers: false }));
    }
    // Refused, with nothing left to try: no pointless password question.
    let s = setup(vec![hop("keyonly", 2200)], User { credentials: vec![Credential::Key(wrong)], ..trusting() });
    let e = s.login.exec("true", true).err().unwrap();
    assert!(matches!(e, Error::Denied { .. }) && e.to_string().contains("tried a key"), "{e}");
    assert!(s.user.questions.lock().is_empty());
}

#[test]
#[ignore = "needs testhost"]
fn rsa_keys_from_ssh_keygen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("id_rsa");
    for (format, bits) in [("RFC4716", "2048"), ("PEM", "3072"), ("PKCS8", "2048")] {
        let _ = std::fs::remove_file(&path);
        let ok = Command::new("ssh-keygen").args(["-q", "-t", "rsa", "-b", bits, "-m", format, "-N", "locked", "-f"]).arg(&path).status();
        assert!(ok.unwrap().success());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(SoftwareKey::parse(&text, None).unwrap().is_none(), "{format}");
        assert!(SoftwareKey::parse(&text, Some("no")).unwrap().is_none(), "{format}");
        let key = SoftwareKey::parse(&text, Some("locked")).unwrap().unwrap();
        assert_eq!(key.info().rsa_bits, Some(bits.parse().unwrap()));
        script(&["key", &key.info().public]);
        let s = setup(vec![hop("keyonly", 2200)], User { credentials: vec![Credential::Key(key)], ..trusting() });
        assert_eq!(output(&s.login, "whoami").0, "keyonly\n", "{format}");
    }
}

/// A key store's key: OpenSSL makes the same ASN.1 signatures.
#[test]
#[ignore = "needs testhost"]
fn platform_key_store_signs() {
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("key.pem");
    let ok =
        Command::new("openssl").args(["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out"]).arg(&pem).output();
    assert!(ok.unwrap().status.success());
    let spki = Command::new("openssl").args(["pkey", "-pubout", "-outform", "DER", "-in"]).arg(&pem).output().unwrap().stdout;
    let public = p256_line(&spki, "phone").unwrap();
    script(&["key", &public]);
    let sign = move |data: &[u8]| {
        let file = dir.path().join("data");
        std::fs::write(&file, data).unwrap();
        Ok(Command::new("openssl").args(["dgst", "-sha256", "-sign"]).arg(&pem).arg(&file).output().unwrap().stdout)
    };
    let credentials = vec![Credential::Stored { id: "k".into(), public: public.clone() }];
    let s = setup(vec![hop("keyonly", 2200)], User { credentials: credentials.clone(), signer: Some(Box::new(sign)), ..trusting() });
    // Several times: signatures vary in length.
    for _ in 0..8 {
        assert_eq!(output(&s.login, "whoami").0, "keyonly\n");
        s.login.reset();
    }
    assert_eq!(s.user.signed.load(Ordering::Relaxed), 8);
    // The user dismissed the fingerprint prompt: go on with the password.
    let mut credentials = credentials;
    credentials.push(password());
    let s = setup(vec![hop("dev", 2200)], User { credentials, signer: Some(Box::new(|_| Err("dismissed".into()))), ..trusting() });
    assert_eq!(output(&s.login, "whoami").0, "dev\n");
    assert_eq!(s.login.logged_in(), Some(LoggedIn { key: false, answers: true }), "the key was no use");
}

#[test]
#[ignore = "needs testhost"]
fn jump_host() {
    // From inside the container, the same sshd is on port 22.
    let s = setup(vec![hop("dev", 2200), hop("fresh", 22)], User { credentials: vec![password()], ..trusting() });
    assert_eq!(output(&s.login, "whoami").0, "fresh\n");
    assert_eq!(s.user.host_questions.lock().len(), 2);
    let s = setup(vec![hop("dev", 2200), hop("fresh", 9)], User { credentials: vec![password()], ..trusting() });
    let e = s.login.exec("true", true).err().unwrap();
    assert!(matches!(e, Error::Unreachable { .. }), "{e}");
}

#[test]
#[ignore = "needs testhost"]
fn host_keys_are_enforced() {
    // Declined: nothing is saved, and no password is sent.
    let s = setup(vec![hop("dev", 2200)], User { credentials: vec![password()], ..User::default() });
    assert!(matches!(s.login.exec("true", true), Err(Error::Cancelled)));
    assert!(s.keys.list().is_empty());
    // Automatic tries don't confirm anything.
    let e = s.login.exec("true", false).err().unwrap();
    assert!(matches!(e, Error::HostKeyUnknown { .. }) && e.to_string().contains("Host key verification failed"), "{e}");

    // Another key of the same type is saved: refused, without a question.
    let s = setup(vec![hop("dev", 2200)], User { credentials: vec![password()], ..trusting() });
    s.login.connect(true).unwrap();
    s.login.reset();
    let other = SoftwareKey::generate(KeyKind::Ed25519, "").unwrap().info();
    std::fs::write(s.keys.path(), format!("[127.0.0.1]:2200 {}\n", other.public)).unwrap();
    match s.login.exec("true", true).err().unwrap() {
        Error::HostKeyChanged { saved, port: 2200, .. } => assert_eq!(saved, other.fingerprint),
        e => panic!("{e}"),
    }
    assert_eq!(s.user.host_questions.lock().len(), 1);
    assert!(s.keys.forget("127.0.0.1", 2200).unwrap());
    s.login.connect(true).unwrap();
}

#[test]
#[ignore = "needs testhost"]
fn large_transfers_and_parallel_commands() {
    let s = setup(vec![hop("dev", 2200)], User { credentials: vec![password()], ..trusting() });
    s.login.connect(true).unwrap();
    let start = Instant::now();
    std::thread::scope(|scope| {
        for i in 0..4 {
            let login = s.login.clone();
            scope.spawn(move || {
                let data: Vec<u8> = (0..8_000_000u32).map(|n| (n.wrapping_mul(31).wrapping_add(i) >> 3) as u8).collect();
                let e = login.exec("cat", true).unwrap();
                let (mut stdin, mut stdout) = (e.stdin, e.stdout);
                let sent = data.clone();
                let writer = std::thread::spawn(move || stdin.write_all(&sent).unwrap());
                let mut back = Vec::new();
                stdout.read_to_end(&mut back).unwrap();
                writer.join().unwrap();
                assert!(back == data);
                assert_eq!(e.control.wait(Duration::from_secs(5)), Some(0));
            });
        }
    });
    eprintln!("64 MB in {:?}", start.elapsed());
}

#[test]
#[ignore = "needs testhost"]
fn kill_and_reset_unblock() {
    let s = setup(vec![hop("dev", 2200)], User { credentials: vec![password()], ..trusting() });
    let mut e = s.login.exec("sleep 60", true).unwrap();
    let control = e.control.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        control.kill();
    });
    let start = Instant::now();
    assert_eq!(e.stdout.read(&mut [0; 8]).unwrap(), 0);
    assert!(start.elapsed() < Duration::from_secs(3) && e.control.ended());
    assert_eq!(e.control.wait(Duration::from_secs(1)), None);

    // Cancel while the user looks at a question.
    let s = setup(vec![hop("dev", 2200)], User { think: Duration::from_millis(1500), ..trusting() });
    let login = s.login.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        login.reset();
    });
    let start = Instant::now();
    assert!(matches!(s.login.exec("true", true), Err(Error::Cancelled)));
    assert!(start.elapsed() < Duration::from_millis(1200), "{:?}", start.elapsed());
}

#[test]
fn nobody_listening() {
    let s = setup(vec![hop("dev", 1)], trusting());
    let e = s.login.exec("true", true).err().unwrap();
    assert!(matches!(e, Error::Unreachable { .. }) && !e.needs_user(), "{e}");
}
