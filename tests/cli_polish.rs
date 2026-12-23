
//! CLI polish: doctor exit codes, human vs --json output, read-only status,
//! daemon cold-start directory creation, and graceful SIGTERM shutdown.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Fresh {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Fresh {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for d in ["cfg", "data", "state", "cache", "home"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        Self { _tmp: tmp, root }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_omog"));
        c.args(args)
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env_remove("NO_COLOR")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn state_dir(&self) -> PathBuf {
        self.root.join("state/omog")
    }

    fn db(&self) -> PathBuf {
        self.state_dir().join("omog.db")
    }

    fn write_config(&self, port: u16) -> PathBuf {
        let cfg_dir = self.root.join("cfg/omog");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let path = cfg_dir.join("config.toml");
        std::fs::write(
            &path,
            format!("bind_addrs = [\"127.0.0.1:{port}\"]\ngive_back_enabled = false\n"),
        )
        .unwrap();
        path
    }

    fn all_files(&self) -> Vec<PathBuf> {
        fn walk(p: &Path, out: &mut Vec<PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    out.push(path.clone());
                    if path.is_dir() {
                        walk(&path, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out.sort();
        out
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn doctor_human_by_default_json_with_flag_and_exit_1_when_unhealthy() {
    let f = Fresh::new();

    let human = f.run(&["doctor"]);
    assert_eq!(human.status.code(), Some(1), "stderr: {}", stderr(&human));
    let text = stdout(&human);
    assert!(text.starts_with("Omog doctor"), "{text}");
    assert!(text.contains("[FAIL]"), "{text}");
    assert!(text.contains("RESULT: NOT OK"), "{text}");
    assert!(serde_json::from_str::<serde_json::Value>(&text).is_err());
    assert!(stderr(&human).is_empty(), "no noisy error line: {}", stderr(&human));

    let json = f.run(&["doctor", "--json"]);
    assert_eq!(json.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["checks"].as_array().unwrap().iter().any(|c| c["ok"] == false));

    // doctor is read-only: nothing created.
    assert!(!f.state_dir().exists());
}

#[test]
fn status_is_read_only_and_supports_human_json_and_bar() {
    let f = Fresh::new();
    let before = f.all_files();

    let human = f.run(&["status"]);
    assert_eq!(human.status.code(), Some(0), "stderr: {}", stderr(&human));
    let text = stdout(&human);
    assert!(text.starts_with("Omog status"), "{text}");
    assert!(text.contains("not initialized"), "{text}");
    assert!(text.contains("Daemon"), "{text}");
    assert!(text.contains("Library"), "{text}");
    assert!(text.contains("Transfers"), "{text}");

    let json = f.run(&["status", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(v["text"], "[omog] idle");
    assert_eq!(v["class"], "idle");
    assert!(v["tooltip"].is_string());

    let bar = f.run(&["status", "--bar"]);
    assert_eq!(bar.status.code(), Some(0));
    let bar_text = stdout(&bar);
    assert_eq!(bar_text.lines().count(), 1, "bar output is single-line JSON");
    let bv: serde_json::Value = serde_json::from_str(&bar_text).unwrap();
    assert_eq!(bv, v, "status --json keeps the same schema as --bar");

    assert!(!f.db().exists(), "status must not create omog.db");
    assert!(!f.state_dir().exists(), "status must not create the state dir");
    assert_eq!(before, f.all_files(), "status must not create any files");
}

#[cfg(unix)]
#[test]
fn daemon_cold_start_creates_dirs_doctor_ok_and_sigterm_exits_zero() {
    let f = Fresh::new();
    let port = free_port();
    f.write_config(port);

    let log = std::fs::File::create(f.root.join("daemon.log")).unwrap();
    let mut child = f
        .cmd(&["daemon", "--mock-engine"])
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();

    // Wait until the daemon answers / is listening.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        if let Some(st) = child.try_wait().unwrap() {
            panic!(
                "daemon exited early: {st}\n{}",
                std::fs::read_to_string(f.root.join("daemon.log")).unwrap_or_default()
            );
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("daemon did not start");
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    for d in [
        "state/omog",
        "data/omog/torrents/incomplete",
        "data/omog/torrents/quarantine",
        "data/omog/library/models",
        "data/omog/library/tools",
    ] {
        assert!(f.root.join(d).is_dir(), "cold start should create {d}");
    }

    let human = f.run(&["doctor"]);
    assert_eq!(human.status.code(), Some(0), "{}", stdout(&human));
    assert!(stdout(&human).contains("RESULT: OK"), "{}", stdout(&human));
    assert!(!stdout(&human).contains("[FAIL]"));

    let json = f.run(&["doctor", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(v["ok"], true);

    let st = f.run(&["status"]);
    assert_eq!(st.status.code(), Some(0));
    assert!(stdout(&st).contains("running"), "{}", stdout(&st));
    assert!(!stdout(&st).contains("not running"), "{}", stdout(&st));
    let sj = f.run(&["status", "--json"]);
    assert!(serde_json::from_str::<serde_json::Value>(&stdout(&sj)).is_ok());
    let sb = f.run(&["status", "--bar"]);
    assert_eq!(stdout(&sb).lines().count(), 1);

    let rc = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(rc.success());

    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("daemon did not exit after SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(status.signal(), None, "daemon must not die from the raw signal");
    assert_eq!(
        status.code(),
        Some(0),
        "log:\n{}",
        std::fs::read_to_string(f.root.join("daemon.log")).unwrap_or_default()
    );
}

