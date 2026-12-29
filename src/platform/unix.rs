use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::ChildStdin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::cli::WorkerArgs;
use crate::platform::{
    run_command_with_timeout, LiveStatus, PowerSource, SpawnRequest, StandbyEvent,
};
use crate::state::{publish_session, read_session, remove_session_file, SessionInfo, StateContext};
use crate::time_util::now_unix;

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_worker_signal(sig: libc::c_int) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = (sig & 0xFF) as u8;
        unsafe {
            let _ = libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

struct OwnedFd(RawFd);

impl OwnedFd {
    fn raw(&self) -> RawFd {
        self.0
    }
}

impl Drop for OwnedFd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

fn create_pipe_cloexec() -> Result<(OwnedFd, OwnedFd), String> {
    let mut fds = [-1 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!(
            "pipe() failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    set_cloexec(fds[0])?;
    set_cloexec(fds[1])?;
    Ok((OwnedFd(fds[0]), OwnedFd(fds[1])))
}

fn set_cloexec(fd: RawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(format!(
            "fcntl(F_GETFD) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(format!(
            "fcntl(F_SETFD) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn set_nonblock(fd: RawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(format!(
            "fcntl(F_GETFL) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(format!(
            "fcntl(F_SETFL) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn open_lock_readonly(path: &Path) -> Option<OwnedFd> {
    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        None
    } else {
        Some(OwnedFd(fd))
    }
}

fn read_pid_from_fd(fd: RawFd) -> Option<u32> {
    unsafe {
        libc::lseek(fd, 0, libc::SEEK_SET);
    }
    let mut buf = [0u8; 64];
    let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    if n <= 0 {
        return None;
    }
    let text = std::str::from_utf8(&buf[..n as usize]).ok()?;
    text.trim()
        .parse::<libc::pid_t>()
        .ok()
        .filter(|&p| p > 1)
        .map(|p| p as u32)
}

fn try_lock_nonblocking(fd: RawFd) -> Result<bool, std::io::Error> {
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Ok(true)
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) || err.raw_os_error() == Some(libc::EAGAIN)
        {
            Ok(false)
        } else {
            Err(err)
        }
    }
}

// Lock the directory, not a removable file: a second command must never
// acquire a different inode while the first is still updating session.txt.
pub fn acquire_control_lock(ctx: &StateContext) -> Result<File, String> {
    ctx.ensure_dir()?;
    let dir = File::open(&ctx.state_dir).map_err(|e| format!("open state directory: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !try_lock_nonblocking(dir.as_raw_fd())
        .map_err(|e| format!("lock state directory: {e}"))?
    {
        if Instant::now() >= deadline {
            return Err("timed out waiting for another antidorm command to finish".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(dir)
}

pub fn print_diagnostics(_power: &PowerSource) {
    use std::os::unix::fs::PermissionsExt;

    let helper = if cfg!(target_os = "macos") {
        "caffeinate"
    } else {
        "systemd-inhibit"
    };
    // Inspect PATH without running a helper or trying to acquire an inhibitor.
    let found = std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            fs::metadata(dir.join(helper))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    });
    let result = if found {
        "found on PATH (permission to inhibit untested)"
    } else {
        "not found on PATH"
    };
    out!("Helper:        {}: {}", helper, result);
}

pub fn query_live_status(ctx: &StateContext) -> LiveStatus {
    let Some(fd) = open_lock_readonly(&ctx.lock_path()) else {
        return LiveStatus {
            active: false,
            request_held: false,
            worker_pid: None,
        };
    };

    match try_lock_nonblocking(fd.raw()) {
        Ok(true) => {
            unsafe {
                libc::flock(fd.raw(), libc::LOCK_UN);
            }
            LiveStatus {
                active: false,
                request_held: false,
                worker_pid: None,
            }
        }
        Ok(false) => {
            let worker_pid = read_pid_from_fd(fd.raw());
            let request_held = if let Some(session) = read_session(ctx) {
                match session.inhibitor_pid {
                    Some(ipid) => process_exists(ipid),
                    None => false,
                }
            } else {
                // Lock is held by the live worker (which exits immediately if its inhibitor dies).
                true
            };
            LiveStatus {
                active: true,
                request_held,
                worker_pid,
            }
        }
        Err(_) => LiveStatus {
            active: false,
            request_held: false,
            worker_pid: None,
        },
    }
}

pub fn stop_worker(ctx: &StateContext) -> Result<bool, String> {
    let Some(fd) = open_lock_readonly(&ctx.lock_path()) else {
        remove_session_file(ctx);
        return Ok(false);
    };

    let stopped = take_worker_lock(fd.raw())?;
    remove_session_file(ctx);
    Ok(stopped)
}

// Both off and replacement need exclusive ownership. Keep the lock until
// the caller finishes cleanup or publishes its own PID.
fn take_worker_lock(fd: RawFd) -> Result<bool, String> {
    let acquire = || try_lock_nonblocking(fd).map_err(|e| format!("worker lock: {e}"));
    if acquire()? {
        return Ok(false);
    }

    // Only signal because the flock is confirmed held by a live worker.
    let pid = read_pid_from_fd(fd)
        .ok_or_else(|| "lock file is held, but worker PID could not be read".to_string())?;

    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(format!("failed to send SIGTERM to worker {}: {}", pid, err));
        }
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if acquire()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for worker {} to release lock",
                pid
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn start_worker(ctx: &StateContext, req: &SpawnRequest, replace: bool) -> Result<(), String> {
    ctx.ensure_dir()?;
    let (read_fd, write_fd) = create_pipe_cloexec()?;
    let write_raw = write_fd.raw();

    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {}", e))?;

    let mut cmd = Command::new(&exe);
    cmd.arg("__worker")
        .arg("--started")
        .arg(req.started_unix.to_string())
        .arg("--ready")
        .arg(write_raw.to_string());
    if let Some(dl) = req.deadline_unix {
        cmd.arg("--deadline").arg(dl.to_string());
    }
    if let Some(pid) = req.watch_pid {
        cmd.arg("--pid").arg(pid.to_string());
    }
    if req.display {
        cmd.arg("--display");
    }
    if req.ac_only {
        cmd.arg("--ac-only");
    }
    if req.away {
        cmd.arg("--away");
    }
    if replace {
        cmd.arg("--replace");
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::fcntl(write_raw, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(write_raw, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn background worker: {}", e))?;
    drop(write_fd);

    // Wait for handshake message on read_fd (longer when handing off from a live worker).
    let mut pfd = libc::pollfd {
        fd: read_fd.raw(),
        events: libc::POLLIN,
        revents: 0,
    };
    let wait_ms = if replace { 8_000 } else { 5_000 };
    let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
    if rc == 0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err("timed out waiting for background worker handshake".to_string());
    }
    if rc < 0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "poll() failed during worker handshake: {}",
            std::io::Error::last_os_error()
        ));
    }

    let mut buf = [0u8; 512];
    let n = unsafe {
        libc::read(
            read_fd.raw(),
            buf.as_mut_ptr() as *mut libc::c_void,
            buf.len(),
        )
    };
    if n <= 0 {
        let _ = child.wait();
        return Err("background worker exited before confirming power hold".to_string());
    }

    let msg = String::from_utf8_lossy(&buf[..n as usize])
        .trim()
        .to_string();
    if msg == "OK" {
        Ok(())
    } else if let Some(err_msg) = msg.strip_prefix("ERR:") {
        let _ = child.wait();
        Err(err_msg.trim().to_string())
    } else {
        let _ = child.wait();
        Err(format!("unexpected worker handshake response: {}", msg))
    }
}

struct UnixInhibitor {
    child: Child,
    #[cfg(target_os = "linux")]
    _keepalive_pipe: Option<ChildStdin>,
    requests: &'static str,
}

impl UnixInhibitor {
    fn acquire(display: bool) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            acquire_linux_inhibitor(display)
        }
        #[cfg(target_os = "macos")]
        {
            acquire_macos_inhibitor(display)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = display;
            Err(
                "unsupported platform: antidorm supports Windows, Linux (systemd), and macOS"
                    .to_string(),
            )
        }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }
}

impl Drop for UnixInhibitor {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        {
            // Closing stdin immediately wakes `__hold-pipe` so `systemd-inhibit` exits cleanly.
            self._keepalive_pipe.take();
        }
        let pid = self.child.id() as libc::pid_t;
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "linux")]
fn acquire_linux_inhibitor(display: bool) -> Result<UnixInhibitor, String> {
    if display {
        return Err(
            "keeping the display on (-d/--display) is not supported on Linux yet (omit -d to keep the system awake)"
                .to_string(),
        );
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {}", e))?;
    let parent_pid = unsafe { libc::getpid() };

    let mut cmd = Command::new("systemd-inhibit");
    cmd.args([
        "--what=idle:sleep",
        "--mode=block",
        "--who=antidorm",
        "--why=antidorm keep-awake session",
    ])
    .arg(&exe)
    .arg("__hold-pipe")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if libc::getppid() != parent_pid {
                libc::_exit(1);
            }
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "unsupported: systemd-inhibit not found (systemd/logind is required on Linux)"
                    .to_string(),
            );
        }
        Err(e) => {
            return Err(format!(
                "unsupported: failed to spawn systemd-inhibit: {}",
                e
            ));
        }
    };

    let keepalive = child.stdin.take();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed to capture systemd-inhibit stdout".to_string())?;
    let mut stderr = child.stderr.take();

    // Wait up to 3s for `__hold-pipe` to write "OK\n", proving systemd-inhibit acquired the lock.
    let mut pfd = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, 3_000) };
    if rc > 0 {
        let mut buf = [0u8; 32];
        let mut stdout_file = stdout;
        if let Ok(n) = stdout_file.read(&mut buf) {
            if n > 0 && std::str::from_utf8(&buf[..n]).unwrap_or("").contains("OK") {
                return Ok(UnixInhibitor {
                    child,
                    _keepalive_pipe: keepalive,
                    requests: "systemd-inhibit(idle:sleep)",
                });
            }
        }
    }

    drop(keepalive);
    let _ = child.kill();
    let _ = child.wait();
    let mut err_text = String::new();
    if let Some(ref mut se) = stderr {
        let _ = se.read_to_string(&mut err_text);
    }
    let detail = err_text.trim();
    if detail.is_empty() {
        Err("unsupported: systemd-inhibit failed to acquire inhibit lock (is systemd-logind running?)".to_string())
    } else {
        Err(format!("unsupported: systemd-inhibit failed: {}", detail))
    }
}

#[cfg(target_os = "linux")]
pub fn run_hold_pipe() -> i32 {
    let mut out = std::io::stdout();
    if out.write_all(b"OK\n").is_err() || out.flush().is_err() {
        return 1;
    }
    let mut stdin = std::io::stdin();
    let mut buf = [0u8; 64];
    loop {
        match stdin.read(&mut buf) {
            Ok(0) => return 0,
            Ok(_) => continue,
            Err(_) => return 0,
        }
    }
}

#[cfg(target_os = "macos")]
fn acquire_macos_inhibitor(display: bool) -> Result<UnixInhibitor, String> {
    let my_pid = std::process::id().to_string();
    let mut cmd = Command::new("caffeinate");
    cmd.arg("-i").arg("-s");
    if display {
        cmd.arg("-d");
    }
    cmd.arg("-w")
        .arg(&my_pid)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch caffeinate: {}", e))?;

    // Brief check to confirm caffeinate did not exit immediately with an error.
    thread::sleep(Duration::from_millis(50));
    if let Ok(Some(status)) = child.try_wait() {
        let mut err_text = String::new();
        if let Some(mut se) = child.stderr.take() {
            let _ = se.read_to_string(&mut err_text);
        }
        return Err(format!(
            "caffeinate exited immediately ({}): {}",
            status,
            err_text.trim()
        ));
    }

    Ok(UnixInhibitor {
        child,
        requests: if display {
            "caffeinate(-i,-s,-d)"
        } else {
            "caffeinate(-i,-s)"
        },
    })
}

fn write_ready_msg(ready_fd: RawFd, msg: &str) {
    let mut file = unsafe { File::from_raw_fd(ready_fd) };
    let _ = file.write_all(msg.as_bytes());
    let _ = file.flush();
}

pub fn run_worker(ctx: &StateContext, args: &WorkerArgs) -> Result<(), String> {
    let ready_fd: RawFd = args
        .ready_token
        .parse()
        .map_err(|_| "invalid ready fd".to_string())?;

    match run_worker_inner(ctx, args, ready_fd) {
        Ok(()) => Ok(()),
        Err((still_open_fd, msg)) => {
            if let Some(fd) = still_open_fd {
                write_ready_msg(fd, &format!("ERR:{}\n", msg));
            }
            Err(msg)
        }
    }
}

fn write_worker_pid(file: &File, pid: u32) -> Result<(), String> {
    use std::os::unix::fs::FileExt;
    file.set_len(0)
        .and_then(|_| file.write_all_at(format!("{pid}\n").as_bytes(), 0))
        .map_err(|e| format!("failed to record worker PID: {e}"))
}

fn run_worker_inner(
    ctx: &StateContext,
    args: &WorkerArgs,
    ready_fd: RawFd,
) -> Result<(), (Option<RawFd>, String)> {
    if let Some(dl) = args.deadline_unix {
        if dl <= now_unix() {
            return Err((
                Some(ready_fd),
                "session deadline has already passed".to_string(),
            ));
        }
    }

    ctx.ensure_dir().map_err(|e| (Some(ready_fd), e))?;

    use std::os::unix::fs::OpenOptionsExt;
    let lock_fd = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(ctx.lock_path())
        .map_err(|e| (Some(ready_fd), format!("failed to open worker lock: {e}")))?;
    let my_pid = std::process::id();

    if !args.replace {
        match try_lock_nonblocking(lock_fd.as_raw_fd()) {
            Ok(true) => {}
            Ok(false) => {
                return Err((
                    Some(ready_fd),
                    "another antidorm worker is already running".to_string(),
                ));
            }
            Err(e) => {
                return Err((Some(ready_fd), format!("flock() failed: {}", e)));
            }
        }
        write_worker_pid(&lock_fd, my_pid).map_err(|e| (Some(ready_fd), e))?;
    }

    // Verify watched PID and optionally set up kernel event fd for zero-polling exit notification.
    let pid_watch_fd = if let Some(wpid) = args.watch_pid {
        if !process_exists(wpid) {
            return Err((Some(ready_fd), format!("process {} does not exist", wpid)));
        }
        open_pid_watcher(wpid)
    } else {
        None
    };

    super::check_power(args.ac_only).map_err(|e| (Some(ready_fd), e))?;

    // Set up self-pipe for SIGTERM / SIGINT / SIGCHLD.
    let (sig_read, sig_write) = create_pipe_cloexec().map_err(|e| (Some(ready_fd), e))?;
    set_nonblock(sig_read.raw()).map_err(|e| (Some(ready_fd), e))?;
    set_nonblock(sig_write.raw()).map_err(|e| (Some(ready_fd), e))?;
    SIGNAL_WRITE_FD.store(sig_write.raw(), Ordering::SeqCst);

    unsafe {
        let mut sa: libc::sigaction = core::mem::zeroed();
        sa.sa_sigaction = handle_worker_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGTERM, &sa, core::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, core::ptr::null_mut());
        libc::sigaction(libc::SIGCHLD, &sa, core::ptr::null_mut());
    }

    let mut inhibitor = UnixInhibitor::acquire(args.display).map_err(|e| {
        SIGNAL_WRITE_FD.store(-1, Ordering::SeqCst);
        (Some(ready_fd), e)
    })?;

    let info = SessionInfo {
        pid: my_pid,
        inhibitor_pid: Some(inhibitor.pid()),
        started_unix: args.started_unix,
        deadline_unix: args.deadline_unix,
        watch_pid: args.watch_pid,
        display: args.display,
        away: false,
        ac_only: args.ac_only,
        requests: inhibitor.requests.to_string(),
    };

    publish_session(ctx, &info, args.replace, || {
        if !take_worker_lock(lock_fd.as_raw_fd())? {
            return Err("previous session ended during update".into());
        }
        write_worker_pid(&lock_fd, my_pid)
    })
    .map_err(|e| {
        SIGNAL_WRITE_FD.store(-1, Ordering::SeqCst);
        (Some(ready_fd), e)
    })?;

    // Confirm to the parent CLI that lock + inhibitor + session file are active.
    write_ready_msg(ready_fd, "OK\n");

    let mut pfds = [
        libc::pollfd {
            fd: sig_read.raw(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: pid_watch_fd.as_ref().map(|f| f.raw()).unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let nfds: libc::nfds_t = if pid_watch_fd.is_some() { 2 } else { 1 };

    'main_loop: loop {
        if inhibitor.has_exited() {
            break;
        }
        if let Some(wpid) = args.watch_pid {
            if !process_exists(wpid) {
                break;
            }
        }

        let timeout_ms: libc::c_int = match args.deadline_unix {
            Some(dl) => {
                let now = now_unix();
                if now >= dl {
                    break;
                }
                let rem = (dl - now).min(60) * 1_000;
                if args.watch_pid.is_some() && pid_watch_fd.is_none() {
                    rem.min(2_000) as libc::c_int
                } else {
                    rem as libc::c_int
                }
            }
            None => {
                if args.watch_pid.is_some() && pid_watch_fd.is_none() {
                    2_000
                } else {
                    -1
                }
            }
        };

        let timeout_ms = if args.ac_only && !(0..=super::AC_CHECK_MS as i32).contains(&timeout_ms) {
            super::AC_CHECK_MS as i32
        } else {
            timeout_ms
        };
        pfds[0].revents = 0;
        pfds[1].revents = 0;
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
        if rc == 0 && super::check_power(args.ac_only).is_err() {
            break;
        }
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }

        if (pfds[0].revents & libc::POLLIN) != 0 {
            let mut buf = [0u8; 32];
            loop {
                let n = unsafe {
                    libc::read(
                        sig_read.raw(),
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                    )
                };
                if n <= 0 {
                    break;
                }
                for &b in &buf[..n as usize] {
                    let sig = b as libc::c_int;
                    if sig == libc::SIGTERM || sig == libc::SIGINT {
                        break 'main_loop;
                    }
                }
            }
        }

        if nfds == 2 && (pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            break;
        }
    }

    SIGNAL_WRITE_FD.store(-1, Ordering::SeqCst);
    drop(inhibitor);

    if let Some(existing) = read_session(ctx) {
        if existing.pid == my_pid {
            remove_session_file(ctx);
        }
    }

    unsafe {
        libc::flock(lock_fd.as_raw_fd(), libc::LOCK_UN);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_pid_watcher(pid: u32) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) } as RawFd;
    if fd >= 0 {
        let _ = set_cloexec(fd);
        Some(OwnedFd(fd))
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn open_pid_watcher(pid: u32) -> Option<OwnedFd> {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return None;
    }
    let _ = set_cloexec(kq);
    let ev = libc::kevent {
        ident: pid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: core::ptr::null_mut(),
    };
    let rc = unsafe { libc::kevent(kq, &ev, 1, core::ptr::null_mut(), 0, core::ptr::null()) };
    if rc < 0 {
        unsafe {
            libc::close(kq);
        }
        None
    } else {
        Some(OwnedFd(kq))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn open_pid_watcher(_pid: u32) -> Option<OwnedFd> {
    None
}

pub fn run_foreground(fg: &crate::cli::RunCommandArgs) -> Result<i32, String> {
    let program = &fg.program;
    let args = &fg.args;
    let limit = fg.duration_secs.map(Duration::from_secs);
    let hold = UnixInhibitor::acquire(fg.display)?;
    let mut child = Command::new(program)
        .args(args)
        .spawn()
        .map_err(|e| format!("failed to start '{}': {}", program, e))?;

    let status = super::with_hold((hold, crate::foreground::register()), limit, || {
        child.wait()
    })
    .map_err(|e| format!("failed waiting for '{}': {}", program, e))?;

    if let Some(code) = status.code() {
        Ok(code)
    } else if let Some(sig) = status.signal() {
        Ok(128 + sig)
    } else {
        Ok(1)
    }
}

pub fn process_exists(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EPERM) {
            return false;
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = fs::read_to_string(format!("/proc/{}/stat", pid)) {
            if let Some(rparen) = stat.rfind(')') {
                if let Some(state_ch) = stat[rparen + 1..].trim_start().chars().next() {
                    if state_ch == 'Z' {
                        return false;
                    }
                }
            }
        }
    }
    true
}

pub fn query_power_source() -> PowerSource {
    #[cfg(target_os = "linux")]
    {
        query_linux_power_source()
    }
    #[cfg(target_os = "macos")]
    {
        query_macos_power_source()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        PowerSource::Unknown
    }
}

#[cfg(target_os = "linux")]
fn query_linux_power_source() -> PowerSource {
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return PowerSource::Unknown;
    };

    let mut mains_online: Option<bool> = None;
    let mut battery_pct: Option<u8> = None;
    let mut charging = false;
    let mut has_battery = false;

    for entry in entries.flatten() {
        let dir = entry.path();
        let kind = fs::read_to_string(dir.join("type")).unwrap_or_default();
        match kind.trim() {
            "Mains" => {
                if let Ok(online) = fs::read_to_string(dir.join("online")) {
                    let is_on = online.trim() == "1";
                    mains_online = Some(mains_online.unwrap_or(false) || is_on);
                }
            }
            "Battery" => {
                has_battery = true;
                if let Ok(cap) = fs::read_to_string(dir.join("capacity")) {
                    if let Ok(pct) = cap.trim().parse::<u8>() {
                        battery_pct = Some(pct.min(100));
                    }
                }
                if let Ok(st) = fs::read_to_string(dir.join("status")) {
                    if st.trim().eq_ignore_ascii_case("Charging") {
                        charging = true;
                    }
                }
            }
            _ => {}
        }
    }

    match mains_online {
        Some(true) => PowerSource::Ac {
            battery_percent: battery_pct,
            charging,
        },
        Some(false) => PowerSource::Battery {
            battery_percent: battery_pct,
        },
        None if has_battery => {
            if charging {
                PowerSource::Ac {
                    battery_percent: battery_pct,
                    charging: true,
                }
            } else {
                PowerSource::Battery {
                    battery_percent: battery_pct,
                }
            }
        }
        None => PowerSource::Unknown,
    }
}

#[cfg(target_os = "macos")]
fn query_macos_power_source() -> PowerSource {
    let mut cmd = Command::new("pmset");
    cmd.args(["-g", "batt"]);
    let Some((ok, out)) = run_command_with_timeout(cmd, Duration::from_millis(1200), 16 * 1024)
    else {
        return PowerSource::Unknown;
    };
    if !ok {
        return PowerSource::Unknown;
    }

    let pct = out
        .split(|c: char| !c.is_ascii_digit() && c != '%')
        .find_map(|tok| tok.strip_suffix('%')?.parse::<u8>().ok())
        .map(|p| p.min(100));
    let charging = out.contains("charging;") && !out.contains("discharging;");

    if out.contains("AC Power") {
        PowerSource::Ac {
            battery_percent: pct,
            charging,
        }
    } else if out.contains("Battery Power") {
        PowerSource::Battery {
            battery_percent: pct,
        }
    } else {
        PowerSource::Unknown
    }
}

pub fn query_last_standby() -> StandbyEvent {
    #[cfg(target_os = "linux")]
    {
        query_linux_last_standby()
    }
    #[cfg(target_os = "macos")]
    {
        query_macos_last_standby()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        StandbyEvent::Unknown
    }
}

#[cfg(target_os = "linux")]
fn query_linux_last_standby() -> StandbyEvent {
    let mut cmd = Command::new("journalctl");
    cmd.args([
        "-t",
        "systemd-sleep",
        "-o",
        "short-unix",
        "-n",
        "30",
        "--no-pager",
        "--reverse",
    ]);
    let Some((ok, out)) = run_command_with_timeout(cmd, Duration::from_millis(1800), 128 * 1024)
    else {
        return StandbyEvent::Unknown;
    };
    if !ok {
        return StandbyEvent::Unknown;
    }

    for line in out.lines() {
        if line.contains("Entering sleep state")
            || line.contains("Performing sleep operation")
            || line.contains("Suspending system")
        {
            if let Some(first) = line.split_whitespace().next() {
                if let Some(sec_str) = first.split('.').next() {
                    if let Ok(ts) = sec_str.parse::<u64>() {
                        return StandbyEvent::Recorded {
                            unix_secs: ts,
                            note: None,
                        };
                    }
                }
            }
        }
    }
    StandbyEvent::NoneRecorded
}

#[cfg(target_os = "macos")]
fn query_macos_last_standby() -> StandbyEvent {
    use crate::time_util::parse_iso8601_utc_to_unix;

    let mut cmd = Command::new("pmset");
    cmd.args(["-g", "log"]);
    let Some((ok, out)) =
        run_command_with_timeout(cmd, Duration::from_millis(1800), 2 * 1024 * 1024)
    else {
        return StandbyEvent::Unknown;
    };
    if !ok {
        return StandbyEvent::Unknown;
    }

    let mut last_ts: Option<u64> = None;
    for line in out.lines() {
        if line.contains("\tSleep ") || line.contains("Entering Sleep state") {
            let candidate = line.get(..25).unwrap_or(line);
            if let Some(ts) = parse_iso8601_utc_to_unix(candidate) {
                last_ts = Some(ts);
            }
        }
    }

    match last_ts {
        Some(ts) => StandbyEvent::Recorded {
            unix_secs: ts,
            note: None,
        },
        None => StandbyEvent::NoneRecorded,
    }
}

pub fn platform_warnings(_power: &PowerSource, _away: bool) -> Vec<String> {
    let mut warnings = vec![
        "Closing the lid, pressing the power button or choosing Sleep may override the request."
            .to_string(),
    ];
    #[cfg(target_os = "linux")]
    warnings.push(
        "Linux support is experimental: systemd-inhibit (idle:sleep) may block manual sleep. Keeping the display on (-d) is not supported yet."
            .to_string(),
    );
    #[cfg(target_os = "macos")]
    warnings.push("macOS support uses caffeinate and is experimental.".to_string());
    warnings
}

pub fn battery_warning(_power: &PowerSource) -> Option<&'static str> {
    None
}

pub fn away_mode_warning_if_applicable() -> Option<&'static str> {
    None
}

fn default_install_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local").join("bin"))
}

pub fn uninstall_binary_and_path(quiet: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {}", e))?;
    let Some(default_dir) = default_install_dir() else {
        if !quiet {
            out!(
                "Binary was not removed because HOME is unset (running from {}).",
                exe.display()
            );
        }
        return Ok(());
    };

    let exe_canon = fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());
    let dir_canon = fs::canonicalize(&default_dir).unwrap_or_else(|_| default_dir.clone());
    let in_default_dir = exe_canon.parent().map(|p| p == dir_canon).unwrap_or(false);

    if !in_default_dir {
        if !quiet {
            out!(
                "Binary was not removed because it is not in the default install directory ({}).",
                default_dir.display()
            );
            out!("Running binary: {}", exe.display());
            out!("Remove it manually (or via `cargo uninstall antidorm`) if desired.");
        }
        return Ok(());
    }

    fs::remove_file(&exe_canon)
        .map_err(|e| format!("failed to remove binary '{}': {}", exe_canon.display(), e))?;
    if !quiet {
        out!("Removed binary {}.", exe_canon.display());
    }
    Ok(())
}
