/// `println!` that ignores a closed pipe (`antidorm status | head -1`) instead of panicking.
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

mod cli;
mod foreground;
mod platform;
mod state;
mod status;
mod time_util;

use std::process::ExitCode;

use crate::cli::{help_text, parse_args, Action, StartSettings, TimingSpec};
use crate::platform::SpawnRequest;
use crate::state::{read_complete_session, StateContext};
use crate::time_util::{next_local_occurrence_unix, now_unix};

const EXIT_OK: u8 = 0;
const EXIT_RUNTIME: u8 = 1;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_args(&raw_args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("antidorm: {}", e);
            eprintln!("Try `antidorm --help` for usage.");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    match run(action) {
        Ok(code) => ExitCode::from(code),
        Err(msg) => {
            eprintln!("antidorm: {}", msg);
            ExitCode::from(EXIT_RUNTIME)
        }
    }
}

fn run(action: Action) -> Result<u8, String> {
    match action {
        Action::Help => {
            out!("{}", help_text());
            Ok(EXIT_OK)
        }
        Action::Version => {
            out!("antidorm {}", env!("CARGO_PKG_VERSION"));
            Ok(EXIT_OK)
        }
        Action::Doctor => {
            status::print_doctor(&StateContext::from_env()?);
            Ok(EXIT_OK)
        }
        Action::IsActive => {
            let live = platform::query_live_status(&StateContext::from_env()?);
            Ok(u8::from(!live.active))
        }
        Action::StatusShort => {
            status::print_short(&StateContext::from_env()?);
            Ok(EXIT_OK)
        }
        Action::StatusJson => {
            status::print_json(&StateContext::from_env()?);
            Ok(EXIT_OK)
        }
        Action::Status => {
            let ctx = StateContext::from_env()?;
            status::print_status(&ctx);
            Ok(EXIT_OK)
        }
        Action::Off { quiet } => {
            let ctx = StateContext::from_env()?;
            let _ctrl = platform::acquire_control_lock(&ctx)?;
            let stopped = platform::stop_worker(&ctx)?;
            if !quiet {
                if stopped {
                    out!("antidorm: stopped.");
                } else {
                    out!("antidorm: already off.");
                }
            }
            Ok(EXIT_OK)
        }
        Action::Toggle { quiet } => {
            let ctx = StateContext::from_env()?;
            let _ctrl = platform::acquire_control_lock(&ctx)?;
            let live = platform::query_live_status(&ctx);
            if live.active {
                platform::stop_worker(&ctx)?;
                if !quiet {
                    out!("antidorm: stopped.");
                }
            } else {
                let req = SpawnRequest {
                    started_unix: now_unix(),
                    deadline_unix: None,
                    watch_pid: None,
                    display: false,
                    away: false,
                    ac_only: false,
                };
                platform::start_worker(&ctx, &req, false)?;
                if !quiet {
                    status::print_start_summary(&ctx);
                }
            }
            Ok(EXIT_OK)
        }
        Action::Extend { seconds, quiet } => {
            let ctx = StateContext::from_env()?;
            let _ctrl = platform::acquire_control_lock(&ctx)?;
            if !platform::query_live_status(&ctx).active {
                return Err("no active session to extend".to_string());
            }
            let now = now_unix();
            let mut req = existing_request(&ctx, now)?;
            let deadline = req
                .deadline_unix
                .ok_or("cannot extend a session without a deadline")?;
            let next = deadline
                .checked_add(seconds)
                .filter(|end| end - now <= cli::MAX_DURATION_SECS)
                .ok_or("cannot extend beyond 365 days from now")?;
            req.deadline_unix = Some(next);
            apply_request(&ctx, &req, true, quiet)
        }
        Action::StartOrUpdate(settings) => handle_start_or_update(settings),
        Action::RunForeground(fg) => {
            if fg.away && !fg.quiet {
                if let Some(warn) = platform::away_mode_warning_if_applicable() {
                    eprintln!("{}", warn);
                }
            }
            let code = platform::run_foreground(&fg)?;
            // Exit directly: `ExitCode` is 8-bit and would turn a child's 256 into success.
            // The power hold is already released when `run_foreground` returns.
            std::process::exit(code)
        }
        Action::Uninstall { quiet } => {
            let ctx = StateContext::from_env()?;
            let _ctrl = platform::acquire_control_lock(&ctx)?;
            let stopped = platform::stop_worker(&ctx)?;
            let removed_files = ctx.remove_owned_files();
            if !quiet {
                if stopped {
                    out!("Stopped active antidorm session.");
                }
                if !removed_files.is_empty() {
                    out!(
                        "Cleaned state files in {}: {}",
                        ctx.state_dir.display(),
                        removed_files.join(", ")
                    );
                } else {
                    out!(
                        "No antidorm state files to remove in {}.",
                        ctx.state_dir.display()
                    );
                }
            }
            platform::uninstall_binary_and_path(quiet)?;
            Ok(EXIT_OK)
        }
        Action::InternalWorker(wargs) => {
            let ctx = StateContext::from_env()?;
            platform::run_worker(&ctx, &wargs)?;
            Ok(EXIT_OK)
        }
        #[cfg(target_os = "linux")]
        Action::InternalHoldPipe => Ok((platform::run_hold_pipe() & 0xFF) as u8),
    }
}

fn existing_request(ctx: &StateContext, now: u64) -> Result<SpawnRequest, String> {
    let session = read_complete_session(ctx).ok_or_else(|| {
        "cannot read existing session settings; specify a duration or run `antidorm off`"
            .to_string()
    })?;
    let started_unix = session.started_unix;
    let deadline_unix = session.deadline_unix;
    let watch_pid = session.watch_pid;
    if let Some(dl) = deadline_unix {
        if dl <= now {
            return Err("existing session deadline has already passed".to_string());
        }
    }
    if let Some(wpid) = watch_pid {
        if !platform::process_exists(wpid) {
            return Err(format!("watched process {} has already exited", wpid));
        }
    }
    Ok(SpawnRequest {
        started_unix,
        deadline_unix,
        watch_pid,
        display: session.display,
        away: session.away,
        ac_only: session.ac_only,
    })
}

fn handle_start_or_update(settings: StartSettings) -> Result<u8, String> {
    let ctx = StateContext::from_env()?;
    let _ctrl = platform::acquire_control_lock(&ctx)?;

    if settings.away && !settings.quiet {
        if let Some(warn) = platform::away_mode_warning_if_applicable() {
            eprintln!("{}", warn);
        }
    }

    let live = platform::query_live_status(&ctx);
    let now = now_unix();

    let req = if settings.flags_only && live.active {
        // Flags-only update: change mode, keep existing deadline, watched PID, and start time.
        let mut request = existing_request(&ctx, now)?;
        if settings.display || settings.away {
            request.display = settings.display;
            request.away = settings.away;
        }
        request.ac_only |= settings.ac_only;
        request
    } else {
        // Full new setting (or starting fresh when inactive).
        if let Some(wpid) = settings.watch_pid {
            if !platform::process_exists(wpid) {
                return Err(format!("process {} does not exist", wpid));
            }
        }
        let deadline_unix = match settings.timing {
            TimingSpec::Indefinite => None,
            TimingSpec::DurationSecs(secs) => Some(now.saturating_add(secs)),
            TimingSpec::Until(clock) => Some(next_local_occurrence_unix(clock)?),
        };
        SpawnRequest {
            started_unix: now,
            deadline_unix,
            watch_pid: settings.watch_pid,
            ac_only: settings.ac_only,
            display: settings.display,
            away: settings.away,
        }
    };

    apply_request(&ctx, &req, live.active, settings.quiet)
}

fn apply_request(
    ctx: &StateContext,
    req: &SpawnRequest,
    active: bool,
    quiet: bool,
) -> Result<u8, String> {
    // Validate Linux -d before disturbing any active session.
    #[cfg(target_os = "linux")]
    if req.display {
        return Err(
            "keeping the display on (-d/--display) is not supported on Linux yet (omit -d to keep the system awake)"
                .to_string(),
        );
    }

    platform::check_power(req.ac_only)?;
    if active {
        // Reject known storage failures before spawning a replacement worker.
        ctx.ensure_dir()?;
        if ctx.session_path().is_dir() {
            return Err("cannot replace session file: path is a directory".to_string());
        }
    }

    platform::start_worker(ctx, req, active)?;

    if !quiet {
        status::print_start_summary(ctx);
    }
    Ok(EXIT_OK)
}
