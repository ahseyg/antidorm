use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::cli::WorkerArgs;
use crate::state::StateContext;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as imp;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as imp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStatus {
    pub active: bool,
    pub request_held: bool,
    pub worker_pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerSource {
    Ac {
        battery_percent: Option<u8>,
        charging: bool,
    },
    Battery {
        battery_percent: Option<u8>,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandbyEvent {
    Recorded {
        unix_secs: u64,
        note: Option<String>,
    },
    NoneRecorded,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct SpawnRequest {
    pub started_unix: u64,
    pub deadline_unix: Option<u64>,
    pub watch_pid: Option<u32>,
    pub display: bool,
    pub away: bool,
    pub ac_only: bool,
}

pub use imp::{acquire_control_lock, print_diagnostics};

pub const AC_CHECK_MS: u32 = 5_000;

fn require_ac(source: PowerSource) -> Result<(), String> {
    match source {
        PowerSource::Ac { .. } => Ok(()),
        PowerSource::Battery { .. } => Err("--ac-only requires AC power (on battery)".into()),
        PowerSource::Unknown => Err("--ac-only cannot confirm AC power".into()),
    }
}

pub fn check_power(ac_only: bool) -> Result<(), String> {
    if ac_only {
        require_ac(query_power_source())?;
    }
    Ok(())
}

#[test]
fn ac_only_fails_closed_on_battery_or_unknown() {
    assert!(require_ac(PowerSource::Unknown).is_err());
    assert!(require_ac(PowerSource::Battery {
        battery_percent: Some(100),
    })
    .is_err());
    assert!(require_ac(PowerSource::Ac {
        charging: false,
        battery_percent: None,
    })
    .is_ok());
}

pub fn query_live_status(ctx: &StateContext) -> LiveStatus {
    imp::query_live_status(ctx)
}

pub fn start_worker(ctx: &StateContext, req: &SpawnRequest, replace: bool) -> Result<(), String> {
    imp::start_worker(ctx, req, replace)
}

pub fn stop_worker(ctx: &StateContext) -> Result<bool, String> {
    imp::stop_worker(ctx)
}

pub fn run_worker(ctx: &StateContext, args: &WorkerArgs) -> Result<(), String> {
    imp::run_worker(ctx, args)
}

#[cfg(target_os = "linux")]
pub fn run_hold_pipe() -> i32 {
    imp::run_hold_pipe()
}

pub fn run_foreground(fg: &crate::cli::RunCommandArgs) -> Result<i32, String> {
    imp::run_foreground(fg)
}

// The hold may be thread-affine. Keep it here and only move the wait to a
// scoped thread. A timeout releases the hold, never the child or its exit code.
fn with_hold<T: Send>(
    hold: impl Sized,
    limit: Option<Duration>,
    wait: impl FnOnce() -> T + Send,
) -> T {
    let Some(limit) = limit else {
        return wait();
    };
    thread::scope(|scope| {
        let (done, finished) = std::sync::mpsc::channel::<()>();
        let waiter = scope.spawn(move || {
            let result = wait();
            drop(done);
            result
        });
        let _ = finished.recv_timeout(limit);
        drop(hold);
        waiter.join().expect("command wait thread panicked")
    })
}

#[test]
fn timeout_releases_the_hold_before_the_command_returns() {
    let (hold, released) = std::sync::mpsc::channel::<()>();
    let code = with_hold(hold, Some(Duration::from_millis(10)), move || {
        assert_eq!(
            released.recv_timeout(Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        42
    });
    assert_eq!(code, 42);
}

pub fn process_exists(pid: u32) -> bool {
    imp::process_exists(pid)
}

pub fn query_power_source() -> PowerSource {
    imp::query_power_source()
}

pub fn query_last_standby() -> StandbyEvent {
    imp::query_last_standby()
}

pub fn platform_warnings(power: &PowerSource, away: bool) -> Vec<String> {
    imp::platform_warnings(power, away)
}

/// Set only when the current power source limits how long the request is honored.
pub fn battery_warning(power: &PowerSource) -> Option<&'static str> {
    imp::battery_warning(power)
}

pub fn away_mode_warning_if_applicable() -> Option<&'static str> {
    imp::away_mode_warning_if_applicable()
}

pub fn uninstall_binary_and_path(quiet: bool) -> Result<(), String> {
    imp::uninstall_binary_and_path(quiet)
}

/// Runs a short-lived diagnostic command with a hard wall-clock timeout and bounded output.
/// Returns `Ok(Some((exit_ok, stdout_text)))` if the command completed before the timeout,
/// or `Ok(None)` if it timed out or could not be spawned.
pub fn run_command_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    max_bytes: usize,
) -> Option<(bool, String)> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    // Read stdout on a short-lived helper thread so the child cannot deadlock on a full pipe.
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while buf.len() < max_bytes {
            let to_read = chunk.len().min(max_bytes - buf.len());
            match stdout.read(&mut chunk[..to_read]) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut sleep_ms = 5u64;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                thread::sleep(Duration::from_millis(sleep_ms).min(remaining));
                sleep_ms = (sleep_ms * 2).min(50);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let status = status?;
    let bytes = reader.join().ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some((status.success(), text))
}
