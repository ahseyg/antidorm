use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_antidorm")
}

struct TestEnv {
    state_dir: PathBuf,
    instance: String,
}

impl TestEnv {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let instance = format!("it-{}-{}-{}", pid, n, label);
        let state_dir = std::env::temp_dir().join(format!("antidorm-{}", instance));
        let _ = fs::remove_dir_all(&state_dir);
        fs::create_dir_all(&state_dir).expect("create isolated state dir");
        Self {
            state_dir,
            instance,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(bin_path())
            .args(args)
            .env("ANTIDORM_STATE_DIR", &self.state_dir)
            .env("ANTIDORM_INSTANCE", &self.instance)
            .output()
            .expect("spawn antidorm binary")
    }

    fn session_path(&self) -> PathBuf {
        self.state_dir.join("session.txt")
    }

    fn read_session(&self) -> HashMap<String, String> {
        let text = fs::read_to_string(self.session_path()).expect("read session.txt");
        let mut map = HashMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        map
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = Command::new(bin_path())
            .args(["off", "-q"])
            .env("ANTIDORM_STATE_DIR", &self.state_dir)
            .env("ANTIDORM_INSTANCE", &self.instance)
            .output();
        let _ = fs::remove_dir_all(&self.state_dir);
    }
}

struct ChildGuard(Child);

impl ChildGuard {
    fn spawn_blocker() -> Self {
        #[cfg(windows)]
        let child = Command::new("findstr")
            .arg("^")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn blocker child");

        #[cfg(unix)]
        let child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn blocker child");

        Self(child)
    }

    fn id(&self) -> u32 {
        self.0.id()
    }

    fn stop(&mut self) {
        let _ = self.0.stdin.take();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[cfg(windows)]
fn pid_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if !h.is_null() && h != INVALID_HANDLE_VALUE {
        let alive = unsafe { WaitForSingleObject(h, 0) == WAIT_TIMEOUT };
        unsafe {
            CloseHandle(h);
        }
        alive
    } else {
        unsafe { GetLastError() == ERROR_ACCESS_DENIED }
    }
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EPERM) {
            return false;
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = fs::read_to_string(format!("/proc/{}/stat", pid)) {
        if let Some(rparen) = stat.rfind(')') {
            if stat[rparen + 1..].trim_start().starts_with('Z') {
                return false;
            }
        }
    }
    true
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    pred()
}

#[test]
fn help_and_version() {
    let env = TestEnv::new("helpver");
    for arg in ["help", "-h", "--help"] {
        let out = env.run(&[arg]);
        assert_eq!(out.status.code(), Some(0), "arg={}", arg);
        assert!(stdout_str(&out).contains("USAGE:"));
    }
    for arg in ["version", "-v", "--version"] {
        let out = env.run(&[arg]);
        assert_eq!(out.status.code(), Some(0), "arg={}", arg);
        assert!(stdout_str(&out).contains(concat!("antidorm ", env!("CARGO_PKG_VERSION"))));
    }
}

#[test]
fn start_status_toggle_and_off_twice() {
    let env = TestEnv::new("toggle");

    let st = env.run(&["status"]);
    assert_eq!(st.status.code(), Some(0));
    assert!(stdout_str(&st).contains("Status:        off"));

    // Calling off twice while inactive is a clean no-op.
    for _ in 0..2 {
        let off = env.run(&["off"]);
        assert_eq!(off.status.code(), Some(0));
        assert!(stdout_str(&off).contains("already off"));
    }

    // Bare `antidorm` toggles on.
    let on = env.run(&[]);
    assert_eq!(on.status.code(), Some(0), "stderr={}", stderr_str(&on));
    let on_out = stdout_str(&on);
    assert!(on_out.contains("antidorm is on"), "out={}", on_out);
    assert!(
        on_out.contains("Ends: when you run `antidorm off`"),
        "out={}",
        on_out
    );
    // Short confirmation only; one extra line is allowed on battery.
    assert!(on_out.lines().count() <= 4, "out={}", on_out);

    let st2 = env.run(&["status"]);
    assert_eq!(st2.status.code(), Some(0));
    let st2_out = stdout_str(&st2);
    assert!(st2_out.contains("Status:        active"));
    assert!(st2_out.contains("OS request:    requested"));
    assert!(st2_out.contains("enforcement unverified"));
    assert!(!st2_out.contains("verified live"));
    assert!(!st2_out.contains("always take precedence"));
    #[cfg(target_os = "linux")]
    assert!(st2_out.contains("may block manual sleep"));
    assert!(st2_out.contains("Remaining:     until off"));

    // Bare `antidorm` toggles off.
    let tog_off = env.run(&[]);
    assert_eq!(tog_off.status.code(), Some(0));
    assert!(stdout_str(&tog_off).contains("stopped"));

    // Calling `off` again after stopping succeeds cleanly.
    let off2 = env.run(&["off"]);
    assert_eq!(off2.status.code(), Some(0));
    assert!(stdout_str(&off2).contains("already off"));
}

#[test]
fn update_never_turns_off_and_flags_only_keeps_deadline() {
    let env = TestEnv::new("update");

    let start = env.run(&["10m", "-q"]);
    assert_eq!(
        start.status.code(),
        Some(0),
        "stderr={}",
        stderr_str(&start)
    );
    let s1 = env.read_session();
    let dl1: u64 = s1["deadline_unix"].parse().expect("deadline1");
    assert_eq!(s1["display"], "false");

    // Updating with a new duration keeps session active with updated deadline.
    let upd = env.run(&["20m"]);
    assert_eq!(upd.status.code(), Some(0), "stderr={}", stderr_str(&upd));
    assert!(stdout_str(&upd).contains("antidorm is on"));
    let s2 = env.read_session();
    let dl2: u64 = s2["deadline_unix"].parse().expect("deadline2");
    assert!(dl2 > dl1, "expected dl2 ({}) > dl1 ({})", dl2, dl1);

    // Flags-only update changes mode and preserves existing deadline.
    #[cfg(not(target_os = "linux"))]
    {
        let disp = env.run(&["-d"]);
        assert_eq!(disp.status.code(), Some(0), "stderr={}", stderr_str(&disp));
        let disp_out = stdout_str(&disp);
        assert!(disp_out.contains("screen stay on"), "out={}", disp_out);
        assert!(stdout_str(&env.run(&["status"])).contains("Mode:          system+display"));
        let s3 = env.read_session();
        assert_eq!(s3["display"], "true");
        assert_eq!(s3["deadline_unix"].parse::<u64>().unwrap(), dl2);
    }

    #[cfg(target_os = "linux")]
    {
        let disp = env.run(&["-d"]);
        assert_eq!(disp.status.code(), Some(1));
        assert!(stderr_str(&disp).contains("not supported"));
        let s3 = env.read_session();
        assert_eq!(s3["deadline_unix"].parse::<u64>().unwrap(), dl2);
    }

    // `on` while active replaces with indefinite system-only session (never turns off).
    let on = env.run(&["on"]);
    assert_eq!(on.status.code(), Some(0), "stderr={}", stderr_str(&on));
    let on_out = stdout_str(&on);
    assert!(on_out.contains("screen may turn off"), "out={}", on_out);
    assert!(on_out.contains("Ends: when you run `antidorm off`"));
    let s4 = env.read_session();
    assert!(!s4.contains_key("deadline_unix"));
    assert_eq!(s4["display"], "false");
}

#[cfg(windows)]
#[test]
fn invalid_state_directory_does_not_stop_active_worker() {
    let env = TestEnv::new("update-path");
    assert!(env.run(&["2m", "-q"]).status.success());
    let before = env.read_session();
    let pid = before["pid"].parse().unwrap();
    // Windows coordinates by instance, independently of the storage path.
    let blocked = env.state_dir.join("not-a-directory");
    fs::write(&blocked, "file").unwrap();
    let update = Command::new(bin_path())
        .arg("3m")
        .env("ANTIDORM_STATE_DIR", blocked)
        .env("ANTIDORM_INSTANCE", &env.instance)
        .output()
        .unwrap();
    assert_eq!(update.status.code(), Some(1));
    assert!(stderr_str(&update).contains("failed to create state directory"));
    assert!(pid_is_alive(pid));
    assert_eq!(before, env.read_session());
}

#[test]
fn directory_at_session_path_does_not_stop_active_worker() {
    let env = TestEnv::new("failed-replace");
    assert!(env.run(&["2m", "-q"]).status.success());
    let pid = env.read_session()["pid"].parse().unwrap();
    // A directory cannot be replaced by the new worker's atomic file rename.
    fs::remove_file(env.session_path()).unwrap();
    fs::create_dir(env.session_path()).unwrap();
    let update = env.run(&["3m", "-q"]);
    assert_eq!(update.status.code(), Some(1));
    assert!(stderr_str(&update).contains("path is a directory"));
    assert!(pid_is_alive(pid));
    assert!(env.session_path().is_dir());
}

#[cfg(windows)]
#[test]
fn locked_session_file_preserves_previous_worker_on_late_update_failure() {
    use std::os::windows::fs::OpenOptionsExt;

    let env = TestEnv::new("locked-replace");
    assert!(env.run(&["2m", "-d", "-q"]).status.success());
    let before = env.read_session();
    let pid: u32 = before["pid"].parse().unwrap();
    // Allow reads and writes, but block deletion and atomic replacement so the
    // replacement worker fails late at session-file replacement.
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(env.session_path())
        .unwrap();

    let update = env.run(&["3m", "-q"]);
    assert_eq!(update.status.code(), Some(1));
    assert!(!stderr_str(&update).contains("previous session stopped"));
    assert!(pid_is_alive(pid));
    assert_eq!(env.read_session(), before);
    let st = stdout_str(&env.run(&["status"]));
    assert!(st.contains("Status:        active"), "out={}", st);
    assert!(st.contains("OS request:    requested"), "out={}", st);

    let ext = env.run(&["extend", "1m", "-q"]);
    assert_eq!(ext.status.code(), Some(1));
    assert!(pid_is_alive(pid));
    assert_eq!(env.read_session(), before);

    drop(lock);
    assert!(env.run(&["off", "-q"]).status.success());
    assert!(wait_until(Duration::from_secs(3), || !pid_is_alive(pid)));
    assert!(stdout_str(&env.run(&["status"])).contains("Status:        off"));
}

#[cfg(unix)]
#[test]
fn helper_failure_preserves_previous_worker_on_late_update_failure() {
    let env = TestEnv::new("helper-replace-fail");
    assert!(env.run(&["2m", "-q"]).status.success());
    let before = env.read_session();
    let pid: u32 = before["pid"].parse().unwrap();

    let empty_path = env.state_dir.join("empty-path");
    fs::create_dir_all(&empty_path).unwrap();

    let update = Command::new(bin_path())
        .args(["3m", "-q"])
        .env("ANTIDORM_STATE_DIR", &env.state_dir)
        .env("ANTIDORM_INSTANCE", &env.instance)
        .env("PATH", &empty_path)
        .output()
        .unwrap();
    assert_eq!(update.status.code(), Some(1));
    assert!(pid_is_alive(pid));
    assert_eq!(env.read_session(), before);
    let st = stdout_str(&env.run(&["status"]));
    assert!(st.contains("Status:        active"), "out={}", st);
    assert!(st.contains("OS request:    requested"), "out={}", st);

    let ext = Command::new(bin_path())
        .args(["extend", "1m", "-q"])
        .env("ANTIDORM_STATE_DIR", &env.state_dir)
        .env("ANTIDORM_INSTANCE", &env.instance)
        .env("PATH", &empty_path)
        .output()
        .unwrap();
    assert_eq!(ext.status.code(), Some(1));
    assert!(pid_is_alive(pid));
    assert_eq!(env.read_session(), before);

    assert!(env.run(&["off", "-q"]).status.success());
    assert!(wait_until(Duration::from_secs(3), || !pid_is_alive(pid)));
    assert!(stdout_str(&env.run(&["status"])).contains("Status:        off"));
}

#[test]
fn failed_update_keeps_original_expiry_and_never_resurrects_ended_hold() {
    let env = TestEnv::new("no-resurrect");
    assert!(env.run(&["3s", "-q"]).status.success());
    let pid: u32 = env.read_session()["pid"].parse().unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(env.session_path())
            .unwrap();
        let failed = env.run(&["10m", "-q"]);
        assert_eq!(failed.status.code(), Some(1));
        assert!(pid_is_alive(pid));
        drop(lock);
    }

    #[cfg(unix)]
    {
        let empty_path = env.state_dir.join("empty-path");
        fs::create_dir_all(&empty_path).unwrap();
        let failed = Command::new(bin_path())
            .args(["10m", "-q"])
            .env("ANTIDORM_STATE_DIR", &env.state_dir)
            .env("ANTIDORM_INSTANCE", &env.instance)
            .env("PATH", &empty_path)
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(1));
        assert!(pid_is_alive(pid));
    }

    // The preserved session must still end at its original ~3s deadline.
    let expired = wait_until(Duration::from_secs(7), || {
        stdout_str(&env.run(&["status"])).contains("Status:        off") && !pid_is_alive(pid)
    });
    assert!(expired, "original session did not expire on schedule");

    // Once expired, extend must fail and must not resurrect the hold.
    assert_eq!(env.run(&["extend", "1m", "-q"]).status.code(), Some(1));
    assert!(stdout_str(&env.run(&["status"])).contains("Status:        off"));

    // A PID-ended hold must likewise never be resurrected.
    let mut watched = ChildGuard::spawn_blocker();
    let watched_pid = watched.id().to_string();
    assert!(env.run(&["--pid", &watched_pid, "-q"]).status.success());
    watched.stop();
    let pid_ended = wait_until(Duration::from_secs(5), || {
        stdout_str(&env.run(&["status"])).contains("Status:        off")
    });
    assert!(pid_ended, "PID-watched session did not end");
    assert_eq!(env.run(&["extend", "1m", "-q"]).status.code(), Some(1));
    assert!(stdout_str(&env.run(&["status"])).contains("Status:        off"));
}

#[test]
fn concurrent_extends_serialize_without_losing_updates() {
    let env = TestEnv::new("concurrent-extend");
    assert!(env.run(&["10m", "-q"]).status.success());
    let initial_dl: u64 = env.read_session()["deadline_unix"].parse().unwrap();

    let dir1 = env.state_dir.clone();
    let inst1 = env.instance.clone();
    let dir2 = env.state_dir.clone();
    let inst2 = env.instance.clone();

    let t1 = thread::spawn(move || {
        Command::new(bin_path())
            .args(["extend", "1m", "-q"])
            .env("ANTIDORM_STATE_DIR", &dir1)
            .env("ANTIDORM_INSTANCE", &inst1)
            .output()
            .expect("spawn extend 1m")
    });
    let t2 = thread::spawn(move || {
        Command::new(bin_path())
            .args(["extend", "2m", "-q"])
            .env("ANTIDORM_STATE_DIR", &dir2)
            .env("ANTIDORM_INSTANCE", &inst2)
            .output()
            .expect("spawn extend 2m")
    });

    let o1 = t1.join().unwrap();
    let o2 = t2.join().unwrap();
    assert!(o1.status.success(), "t1 stderr={}", stderr_str(&o1));
    assert!(o2.status.success(), "t2 stderr={}", stderr_str(&o2));

    let final_dl: u64 = env.read_session()["deadline_unix"].parse().unwrap();
    assert_eq!(final_dl, initial_dl + 180);
    assert!(stdout_str(&env.run(&["status"])).contains("Status:        active"));
}

#[test]
fn extend_preserves_session_settings_and_watched_process() {
    let env = TestEnv::new("extend");
    let mut child = ChildGuard::spawn_blocker();
    let pid = child.id().to_string();
    let mut args = vec!["10m", "--pid", &pid];
    if !cfg!(target_os = "linux") {
        args.push("-d");
    }
    assert!(env.run(&args).status.success());
    let before = env.read_session();
    let result = env.run(&["extend", "1h30m", "-q"]);
    assert!(result.status.success(), "{}", stderr_str(&result));
    assert!(result.stdout.is_empty());
    let after = env.read_session();
    for key in ["watch_pid", "display", "away", "started_unix"] {
        assert_eq!(before[key], after[key]);
    }
    assert_eq!(
        after["deadline_unix"].parse::<u64>().unwrap(),
        before["deadline_unix"].parse::<u64>().unwrap() + 5400
    );
    child.stop();
    let path = env.session_path();
    assert!(wait_until(Duration::from_secs(5), || !path.exists()));
}

#[test]
fn extend_rejects_invalid_updates_without_replacing_the_worker() {
    let env = TestEnv::new("extend-invalid");
    assert_eq!(env.run(&["extend", "10m"]).status.code(), Some(1));
    assert!(!env.session_path().exists());
    for args in [
        vec!["extend"],
        vec!["extend", "0s"],
        vec!["extend", "1m", "-d"],
    ] {
        assert_eq!(env.run(&args).status.code(), Some(2));
    }
    for mode in ["on", "2m"] {
        assert!(env.run(&[mode]).status.success());
        let before = env.read_session();
        assert_eq!(env.run(&["extend", "365d"]).status.code(), Some(1));
        assert_eq!(env.read_session(), before);
    }
    let pid = env.read_session()["pid"].parse().unwrap();
    fs::write(env.session_path(), "broken").unwrap();
    assert_eq!(env.run(&["extend", "1m"]).status.code(), Some(1));
    assert!(pid_is_alive(pid));
}

#[test]
fn json_status_distinguishes_off_timed_indefinite_and_damaged() {
    let env = TestEnv::new("status-json");
    let json = || {
        let result = env.run(&["status", "--json"]);
        assert!(result.status.success(), "{}", stderr_str(&result));
        assert!(result.stderr.is_empty());
        let line = stdout_str(&result);
        assert_eq!(line.lines().count(), 1);
        line
    };
    assert!(json().contains(r#""active":false"#));
    assert!(env.run(&["on"]).status.success());
    assert!(json().contains(r#""timing":"indefinite""#));
    assert!(env.run(&["2m"]).status.success());
    let before = env.read_session();
    let line = json();
    assert!(line.contains(r#""timing":"timed""#));
    assert!(line.contains(r#""request_acquired":true"#));
    assert_eq!(before, env.read_session());
    fs::write(env.session_path(), "broken").unwrap();
    let unknown = json();
    assert!(unknown.contains(r#""active":true"#));
    assert!(unknown.contains(r#""timing":"unknown""#));
    assert!(unknown.contains(r#""request_acquired":null"#));
    assert_eq!(env.run(&["status", "--json", "-d"]).status.code(), Some(2));
}

#[test]
fn doctor_is_read_only_and_reports_platform_limits_even_when_off() {
    let env = TestEnv::new("doctor");
    let result = env.run(&["doctor"]);
    assert!(result.status.success(), "{}", stderr_str(&result));
    assert!(!env.session_path().exists());
    let text = stdout_str(&result);
    for field in ["Platform:", "Status:", "Power source:", "Last standby:"] {
        assert!(text.contains(field), "{text}");
    }
    #[cfg(windows)]
    for field in ["Modern Standby:", "Sleep timeout:", "Display timeout:"] {
        assert!(text.contains(field), "{text}");
    }
    #[cfg(target_os = "linux")]
    assert!(text.contains("systemd-inhibit"));
    #[cfg(target_os = "macos")]
    assert!(text.contains("caffeinate"));
    assert!(env.run(&["2m"]).status.success());
    let before = env.read_session();
    let active = env.run(&["doctor"]);
    assert!(stdout_str(&active).contains("Status:        active"));
    assert_eq!(env.run(&["doctor", "-d"]).status.code(), Some(2));
    assert_eq!(env.read_session(), before);
}

#[test]
fn quick_status_is_silent_or_one_line_and_never_updates() {
    let env = TestEnv::new("quick-status");
    let active = |code| {
        let out = env.run(&["is-active"]);
        assert_eq!(out.status.code(), Some(code));
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    };
    let short = || {
        let out = env.run(&["status", "--short"]);
        assert!(out.status.success());
        let text = stdout_str(&out);
        assert_eq!(text.lines().count(), 1);
        text.trim().to_string()
    };
    active(1);
    assert_eq!(short(), "off");
    assert!(env.run(&["on"]).status.success());
    active(0);
    assert_eq!(short(), "active until off");
    let child = ChildGuard::spawn_blocker();
    let pid = child.id().to_string();
    assert!(env.run(&["2m", "--pid", &pid]).status.success());
    let before = env.read_session();
    let summary = short();
    assert!(summary.contains("left") && summary.contains(&pid));
    for args in [["is-active", "-d"], ["status", "-q"]] {
        assert_eq!(env.run(&args).status.code(), Some(2));
    }
    assert_eq!(env.read_session(), before);
    fs::write(env.session_path(), "damaged").unwrap();
    active(0);
    assert_eq!(short(), "active (details unknown)");
    assert!(env.run(&["off"]).status.success());
    active(1);
}

#[test]
fn timed_foreground_preserves_exit_code_and_background_session() {
    let env = TestEnv::new("timed-foreground");
    assert!(env.run(&["2m"]).status.success());
    let before = env.read_session();
    #[cfg(windows)]
    let args = ["1s", "--", "cmd", "/D", "/C", "set /p line= >nul & exit 42"];
    #[cfg(unix)]
    let args = ["1s", "--", "sh", "-c", "read line; exit 42"];
    let mut child = Command::new(bin_path())
        .args(args)
        .env("ANTIDORM_STATE_DIR", &env.state_dir)
        .env("ANTIDORM_INSTANCE", &env.instance)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(1500));
    let still_running = child.try_wait().unwrap().is_none();
    drop(child.stdin.take());
    let status = child.wait().unwrap();
    assert!(still_running);
    assert_eq!(status.code(), Some(42));
    assert_eq!(env.read_session(), before);
}

#[test]
fn ac_only_requires_confirmed_power_and_survives_extension() {
    let env = TestEnv::new("ac-only");
    assert!(env.run(&["2m"]).status.success());
    let before = env.read_session();
    let json = stdout_str(&env.run(&["status", "--json"]));
    let update = env.run(&["5m", "--ac-only"]);
    if json.contains(r#""power_source":"ac""#) {
        assert!(update.status.success(), "{}", stderr_str(&update));
        assert!(stdout_str(&update).contains("AC"));
        assert!(env.run(&["extend", "1m"]).status.success());
        assert_eq!(env.read_session()["ac_only"], "true");
        assert!(stdout_str(&env.run(&["status", "--json"])).contains(r#""ac_only":true"#));
        assert!(stdout_str(&env.run(&["status"])).contains("AC only"));
    } else {
        assert_eq!(update.status.code(), Some(1));
        assert_eq!(before, env.read_session());
    }
    assert_eq!(env.run(&["--ac-only", "--", "test"]).status.code(), Some(2));
}

#[test]
fn expiry_stops_worker() {
    let env = TestEnv::new("expiry");

    let start = env.run(&["2s", "-q"]);
    assert_eq!(
        start.status.code(),
        Some(0),
        "stderr={}",
        stderr_str(&start)
    );
    let pid: u32 = env.read_session()["pid"].parse().expect("worker pid");
    assert!(pid_is_alive(pid));

    let stopped = wait_until(Duration::from_secs(7), || {
        let st = env.run(&["status"]);
        stdout_str(&st).contains("Status:        off") && !pid_is_alive(pid)
    });
    assert!(stopped, "worker {} did not expire automatically", pid);
    assert!(!env.session_path().exists());
}

#[cfg(not(target_os = "linux"))]
#[test]
fn flags_only_update_preserves_worker_when_session_is_unreadable() {
    let env = TestEnv::new("bad-update");
    let start = env.run(&["2m", "-q"]);
    assert!(start.status.success(), "{}", stderr_str(&start));
    let pid: u32 = env.read_session()["pid"].parse().unwrap();
    let path = env.session_path();
    let text = fs::read_to_string(&path).unwrap();
    let (prefix, _) = text.split_once("deadline_unix=").unwrap();

    for damaged in ["broken", prefix] {
        fs::write(&path, damaged).unwrap();
        let update = env.run(&["-d"]);
        assert_eq!(update.status.code(), Some(1));
        assert!(pid_is_alive(pid));
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        let status = stdout_str(&env.run(&["status"]));
        assert!(status.contains("Remaining:     unknown"));
    }

    fs::remove_file(&path).unwrap();
    assert_eq!(env.run(&["-d"]).status.code(), Some(1));
    assert!(pid_is_alive(pid));
    assert!(!path.exists());
    assert!(env.run(&["off"]).status.success());
    assert!(wait_until(Duration::from_secs(5), || !pid_is_alive(pid)));
}

#[test]
fn corrupt_session_file_then_off_leaves_no_process() {
    let env = TestEnv::new("corrupt");

    let start = env.run(&["on", "-q"]);
    assert_eq!(
        start.status.code(),
        Some(0),
        "stderr={}",
        stderr_str(&start)
    );
    let pid: u32 = env.read_session()["pid"].parse().expect("worker pid");
    assert!(pid_is_alive(pid));

    fs::write(env.session_path(), "corrupt garbage\nnot=valid\n").expect("corrupt session.txt");

    let st = env.run(&["status"]);
    assert_eq!(st.status.code(), Some(0));
    let st_out = stdout_str(&st);
    assert!(st_out.contains("Status:        active"), "out={}", st_out);
    assert!(st_out.contains("OS request:    unknown"), "out={}", st_out);

    let off = env.run(&["off"]);
    assert_eq!(off.status.code(), Some(0), "stderr={}", stderr_str(&off));
    assert!(stdout_str(&off).contains("stopped"));

    let exited = wait_until(Duration::from_secs(3), || !pid_is_alive(pid));
    assert!(exited, "worker process {} remained alive after off", pid);
    assert!(!env.session_path().exists());
}

#[test]
fn watch_pid_exits_and_rejects_missing_pid() {
    let env = TestEnv::new("pid");

    let missing = env.run(&["--pid", "99999999", "-q"]);
    assert_eq!(missing.status.code(), Some(1));

    let mut target = ChildGuard::spawn_blocker();
    let target_pid = target.id().to_string();

    let start = env.run(&["--pid", &target_pid, "-q"]);
    assert_eq!(
        start.status.code(),
        Some(0),
        "stderr={}",
        stderr_str(&start)
    );
    let s1 = env.read_session();
    let worker_pid: u32 = s1["pid"].parse().expect("worker pid");
    assert_eq!(s1["watch_pid"], target_pid);

    // Flags-only update preserves watched PID as well.
    #[cfg(not(target_os = "linux"))]
    {
        let upd = env.run(&["-d", "-q"]);
        assert_eq!(upd.status.code(), Some(0), "stderr={}", stderr_str(&upd));
        let s2 = env.read_session();
        assert_eq!(s2["watch_pid"], target_pid);
        assert_eq!(s2["display"], "true");
    }

    target.stop();

    let ended = wait_until(Duration::from_secs(5), || {
        let st = env.run(&["status"]);
        stdout_str(&st).contains("Status:        off") && !pid_is_alive(worker_pid)
    });
    assert!(ended, "worker did not stop after watched process exited");
}

#[test]
fn foreground_command_propagates_exit_code_and_preserves_background() {
    let env = TestEnv::new("fg");

    let bg = env.run(&["on", "-q"]);
    assert_eq!(bg.status.code(), Some(0), "stderr={}", stderr_str(&bg));
    let bg_pid = env.read_session()["pid"].clone();

    #[cfg(windows)]
    let ok_out = env.run(&["--", "cmd", "/C", "exit", "0"]);
    #[cfg(unix)]
    let ok_out = env.run(&["--", "sh", "-c", "exit 0"]);
    assert_eq!(ok_out.status.code(), Some(0));

    #[cfg(windows)]
    let fail_out = env.run(&["--", "cmd", "/C", "exit", "42"]);
    #[cfg(unix)]
    let fail_out = env.run(&["--", "sh", "-c", "exit 42"]);
    assert_eq!(fail_out.status.code(), Some(42));

    // Background session must remain undisturbed with the same worker PID.
    let st = env.run(&["status"]);
    assert_eq!(st.status.code(), Some(0));
    assert!(stdout_str(&st).contains("Status:        active"));
    assert_eq!(env.read_session()["pid"], bg_pid);
}

#[test]
fn foreground_holds_show_count_in_human_status_only_and_ignore_off() {
    let env = TestEnv::new("fg-status");

    let initial = stdout_str(&env.run(&["status"]));
    assert!(initial.contains("Status:        off"));
    assert!(!initial.contains("Foreground:"));

    let spawn_fg = |marker: &str| {
        #[cfg(windows)]
        let script = format!("set /p line= >nul & rem {}", marker);
        #[cfg(windows)]
        let args = vec!["--", "cmd", "/D", "/C", &script];
        #[cfg(unix)]
        // Closing stdin is the test's release signal. POSIX read returns 1 on EOF.
        let args = vec!["--", "sh", "-c", "read line; exit 0", marker];

        Command::new(bin_path())
            .args(&args)
            .env("ANTIDORM_STATE_DIR", &env.state_dir)
            .env("ANTIDORM_INSTANCE", &env.instance)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn foreground antidorm")
    };

    let mut fg1 = ChildGuard(spawn_fg("antidorm_private_marker_one"));
    let seen_one = wait_until(Duration::from_secs(5), || {
        stdout_str(&env.run(&["status"])).contains("Foreground:    1 active sleep hold")
    });
    assert!(seen_one, "first foreground hold did not appear in status");

    // Human status shows the count while background is off, never argv or command names.
    let st1 = stdout_str(&env.run(&["status"]));
    assert!(st1.contains("Status:        off"), "out={}", st1);
    assert!(
        st1.contains("Foreground:    1 active sleep hold"),
        "out={}",
        st1
    );
    assert!(!st1.contains("antidorm_private_marker_one"), "out={}", st1);
    assert!(!st1.contains("set /p"), "out={}", st1);
    assert!(!st1.contains("read line"), "out={}", st1);

    // short / json / is-active remain strictly background-only.
    assert_eq!(stdout_str(&env.run(&["status", "--short"])).trim(), "off");
    let json = stdout_str(&env.run(&["status", "--json"]));
    assert!(json.contains(r#""active":false"#), "json={}", json);
    assert!(!json.contains("foreground"), "json={}", json);
    let active = env.run(&["is-active"]);
    assert_eq!(active.status.code(), Some(1));
    assert!(active.stdout.is_empty() && active.stderr.is_empty());

    // Second concurrent foreground hold increments the count.
    let mut fg2 = ChildGuard(spawn_fg("antidorm_private_marker_two"));
    let seen_two = wait_until(Duration::from_secs(5), || {
        stdout_str(&env.run(&["status"])).contains("Foreground:    2 active sleep holds")
    });
    assert!(seen_two, "second foreground hold did not appear in status");

    // Background session and foreground holds coexist in status; `off` only stops background.
    assert!(env.run(&["2m", "-q"]).status.success());
    let st_both = stdout_str(&env.run(&["status"]));
    assert!(st_both.contains("Status:        active"), "out={}", st_both);
    assert!(
        st_both.contains("Foreground:    2 active sleep holds"),
        "out={}",
        st_both
    );
    assert!(!st_both.contains("antidorm_private_marker_two"));

    assert!(env.run(&["off", "-q"]).status.success());
    let st_after_off = stdout_str(&env.run(&["status"]));
    assert!(
        st_after_off.contains("Status:        off"),
        "out={}",
        st_after_off
    );
    assert!(
        st_after_off.contains("Foreground:    2 active sleep holds"),
        "out={}",
        st_after_off
    );

    drop(fg1.0.stdin.take());
    assert!(fg1.0.wait().unwrap().success());
    let back_to_one = wait_until(Duration::from_secs(5), || {
        stdout_str(&env.run(&["status"])).contains("Foreground:    1 active sleep hold")
    });
    assert!(back_to_one, "count did not drop to 1 after first fg exit");

    drop(fg2.0.stdin.take());
    assert!(fg2.0.wait().unwrap().success());
    let back_to_zero = wait_until(Duration::from_secs(5), || {
        !stdout_str(&env.run(&["status"])).contains("Foreground:")
    });
    assert!(back_to_zero, "foreground line remained after all fg exited");
}

#[test]
fn timed_foreground_hold_clears_from_status_before_child_exits() {
    let env = TestEnv::new("fg-timed-status");

    #[cfg(windows)]
    let args = ["3s", "--", "cmd", "/D", "/C", "set /p line= >nul & exit 42"];
    #[cfg(unix)]
    let args = ["3s", "--", "sh", "-c", "read line; exit 42"];

    let mut child = ChildGuard(
        Command::new(bin_path())
            .args(args)
            .env("ANTIDORM_STATE_DIR", &env.state_dir)
            .env("ANTIDORM_INSTANCE", &env.instance)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let appeared = wait_until(Duration::from_secs(2), || {
        stdout_str(&env.run(&["status"])).contains("Foreground:    1 active sleep hold")
    });
    assert!(appeared, "timed foreground hold did not appear in status");

    let cleared = wait_until(Duration::from_secs(6), || {
        !stdout_str(&env.run(&["status"])).contains("Foreground:")
    });
    assert!(cleared, "expired foreground hold remained in status");
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "child should still be running after hold timeout"
    );

    drop(child.0.stdin.take());
    let status = child.0.wait().unwrap();
    assert_eq!(status.code(), Some(42));
}

#[test]
fn killed_foreground_hold_cleans_up_without_stale_entries() {
    let env = TestEnv::new("fg-crash");

    #[cfg(windows)]
    let args = ["--", "cmd", "/D", "/C", "set /p line= >nul"];
    #[cfg(unix)]
    let args = ["--", "sh", "-c", "read line"];

    let mut child = ChildGuard(
        Command::new(bin_path())
            .args(args)
            .env("ANTIDORM_STATE_DIR", &env.state_dir)
            .env("ANTIDORM_INSTANCE", &env.instance)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let appeared = wait_until(Duration::from_secs(5), || {
        stdout_str(&env.run(&["status"])).contains("Foreground:    1 active sleep hold")
    });
    assert!(appeared, "foreground hold did not appear before kill");

    // Hard-kill the antidorm wrapper while its stdin pipe is still held open so
    // the grandchild remains alive; the lock must not be inherited or go stale.
    let _ = child.0.kill();
    let _ = child.0.wait();

    let cleared = wait_until(Duration::from_secs(3), || {
        !stdout_str(&env.run(&["status"])).contains("Foreground:")
    });
    assert!(cleared, "killed foreground hold stayed in status");

    let remaining_fg_locks: Vec<String> = fs::read_dir(&env.state_dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("fg-") && n.ends_with(".lock"))
        .collect();
    assert!(
        remaining_fg_locks.is_empty(),
        "stale foreground lock files remained: {:?}",
        remaining_fg_locks
    );

    // Let the grandchild read EOF and exit cleanly.
    drop(child.0.stdin.take());
}

#[test]
fn until_schedules_future_deadline() {
    let env = TestEnv::new("until");

    let out = env.run(&["--until", "23:59", "-q"]);
    assert_eq!(out.status.code(), Some(0), "stderr={}", stderr_str(&out));
    let s = env.read_session();
    let started: u64 = s["started_unix"].parse().expect("started");
    let deadline: u64 = s["deadline_unix"].parse().expect("deadline");
    assert!(deadline > started);
    assert!(deadline - started <= 25 * 3600);
}

#[test]
fn bad_inputs_return_exit_code_2() {
    let env = TestEnv::new("bad");

    let cases: &[&[&str]] = &[
        &["--unknown-flag"],
        &["1h", "30m"],
        &["1h", "--until", "12:00"],
        &["0"],
        &["0s"],
        &["366d"],
        &["999999"],
        &["--until", "25:00"],
        &["--until", "12:60"],
        &["--pid", "0"],
        &["--pid", "notanumber"],
        &["--"],
        &["10m", "5m", "--", "echo", "hi"],
        &["status", "extra"],
    ];

    for args in cases {
        let out = env.run(args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {:?}, got {:?}, stderr={}",
            args,
            out.status.code(),
            stderr_str(&out)
        );
    }

    #[cfg(not(windows))]
    {
        let out = env.run(&["-a"]);
        assert_eq!(out.status.code(), Some(2));
    }
}
