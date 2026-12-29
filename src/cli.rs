use crate::time_util::LocalClockTime;

pub const MAX_DURATION_SECS: u64 = 365 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingSpec {
    Indefinite,
    DurationSecs(u64),
    Until(LocalClockTime),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSettings {
    pub timing: TimingSpec,
    pub watch_pid: Option<u32>,
    pub ac_only: bool,
    pub display: bool,
    pub away: bool,
    pub quiet: bool,
    /// True when the invocation only supplied mode flags (`-d`/`-a`) without
    /// a duration, `on`, `--until`, or `--pid`.
    pub flags_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCommandArgs {
    pub duration_secs: Option<u64>,
    pub display: bool,
    pub away: bool,
    pub quiet: bool,
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerArgs {
    pub started_unix: u64,
    pub deadline_unix: Option<u64>,
    pub watch_pid: Option<u32>,
    pub ac_only: bool,
    pub display: bool,
    pub away: bool,
    pub replace: bool,
    pub ready_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle {
        quiet: bool,
    },
    StartOrUpdate(StartSettings),
    Extend {
        seconds: u64,
        quiet: bool,
    },
    Off {
        quiet: bool,
    },
    Status,
    StatusJson,
    StatusShort,
    IsActive,
    Doctor,
    Help,
    Version,
    Uninstall {
        quiet: bool,
    },
    RunForeground(RunCommandArgs),
    InternalWorker(WorkerArgs),
    #[cfg(target_os = "linux")]
    InternalHoldPipe,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub message: String,
}

impl CliError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub fn help_text() -> &'static str {
    "\
antidorm - keep your computer awake

USAGE:
    antidorm                          Toggle keep-awake session (start indefinitely / stop)
    antidorm <duration> [options]     Keep awake for duration (e.g. 2h, 90m, 1h30m, 45, 1.5h, 30s)
    antidorm on [duration] [options]  Start or update session (indefinite if no duration given)
    antidorm extend <duration> [-q]   Add time to an active deadline (max 365 days remaining)
    antidorm off [-q]                 Stop active session
    antidorm status                   Show current session status, power state, and last standby
    antidorm status --json            Print one JSON object for scripts
    antidorm status --short           Print a single line about the background session
    antidorm is-active                Silent check: exit 0 for active, 1 for off
    antidorm doctor                   Inspect power settings and platform limits (read-only)
    antidorm [duration] [options] -- <cmd> ...
        Hold while the command runs. A duration limits only the hold, not the command.
    antidorm uninstall [-q]           Stop session, clean state files, and remove default install
    antidorm help | -h | --help       Show this help message
    antidorm version | -v | --version Show version

OPTIONS:
    -d, --display        Keep the display on as well
    -a, --away           Request Windows Away Mode (Windows only; no effect on Modern Standby)
    -q, --quiet          Suppress normal output (errors still go to stderr)
        --ac-only        End the background hold if AC power is lost or unknown
        --until HH:MM    Keep awake until next local occurrence of HH:MM (cannot combine with duration)
        --pid N          Keep awake until process N exits (or deadline, whichever comes first)

DURATION FORMAT:
    Bare numbers are minutes (45 -> 45m, 1.5 -> 1m30s).
    Units: d (days), h (hours), m (minutes), s (seconds).
    Examples: 30s, 45, 90m, 1.5h, 1h30m, 2h15m30s. Max: 365 days.

UPDATING AN ACTIVE SESSION:
    A new duration replaces the deadline. Use extend to add time instead.
    Flags-only commands (e.g. `antidorm -d`) change the mode while keeping the current
    deadline and watched PID. Only bare `antidorm` and `antidorm off` stop a session."
}

pub fn parse_args<I, S>(args: I) -> Result<Action, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();

    if raw.is_empty() {
        return Ok(Action::Toggle { quiet: false });
    }

    // Internal worker modes (hidden from help)
    if raw[0] == "__worker" {
        return parse_worker_args(&raw[1..]);
    }
    #[cfg(target_os = "linux")]
    if raw[0] == "__hold-pipe" {
        if raw.len() != 1 {
            return Err(CliError::new("unexpected arguments for internal helper"));
        }
        return Ok(Action::InternalHoldPipe);
    }

    // Check for `--` foreground command separator
    if let Some(sep_idx) = raw.iter().position(|a| a == "--") {
        return parse_foreground_args(&raw[..sep_idx], &raw[sep_idx + 1..]);
    }

    // Single-keyword / special subcommands
    match raw[0].as_str() {
        "help" | "-h" | "--help" => {
            if raw.len() > 1 {
                return Err(CliError::new(format!(
                    "unexpected argument '{}' after '{}'",
                    raw[1], raw[0]
                )));
            }
            return Ok(Action::Help);
        }
        "version" | "-v" | "--version" => {
            if raw.len() > 1 {
                return Err(CliError::new(format!(
                    "unexpected argument '{}' after '{}'",
                    raw[1], raw[0]
                )));
            }
            return Ok(Action::Version);
        }
        "status" if raw.len() == 2 && raw[1] == "--json" => return Ok(Action::StatusJson),
        "doctor" if raw.len() == 1 => return Ok(Action::Doctor),
        "doctor" => return Err(CliError::new("doctor takes no arguments")),
        "status" if raw.len() == 2 && raw[1] == "--short" => return Ok(Action::StatusShort),
        "is-active" if raw.len() == 1 => return Ok(Action::IsActive),
        "is-active" => return Err(CliError::new("is-active takes no arguments")),
        "status" => {
            if raw.len() > 1 {
                return Err(CliError::new(format!(
                    "unexpected argument '{}' for 'status'",
                    raw[1]
                )));
            }
            return Ok(Action::Status);
        }
        "extend" => {
            let quiet = match &raw[1..] {
                [_] => false,
                [_, flag] if matches!(flag.as_str(), "-q" | "--quiet") => true,
                _ => return Err(CliError::new("usage: antidorm extend <duration> [-q]")),
            };
            return Ok(Action::Extend {
                seconds: parse_duration_secs(&raw[1])?,
                quiet,
            });
        }
        "off" => {
            let mut quiet = false;
            for arg in &raw[1..] {
                match arg.as_str() {
                    "-q" | "--quiet" => quiet = true,
                    other => {
                        return Err(CliError::new(format!(
                            "unexpected argument '{}' for 'off'",
                            other
                        )))
                    }
                }
            }
            return Ok(Action::Off { quiet });
        }
        "uninstall" => {
            let mut quiet = false;
            for arg in &raw[1..] {
                match arg.as_str() {
                    "-q" | "--quiet" => quiet = true,
                    other => {
                        return Err(CliError::new(format!(
                            "unexpected argument '{}' for 'uninstall'",
                            other
                        )))
                    }
                }
            }
            return Ok(Action::Uninstall { quiet });
        }
        _ => {}
    }

    let mut has_on = false;
    let mut duration_secs: Option<u64> = None;
    let mut until_time: Option<LocalClockTime> = None;
    let mut watch_pid: Option<u32> = None;
    let mut ac_only = false;
    let mut display = false;
    let mut away = false;
    let mut quiet = false;

    let mut i = 0;
    while i < raw.len() {
        let arg = raw[i].as_str();
        match arg {
            "on" => {
                if has_on {
                    return Err(CliError::new("duplicate 'on' keyword"));
                }
                has_on = true;
            }
            "off" | "status" | "help" | "version" | "uninstall" => {
                return Err(CliError::new(format!(
                    "command '{}' cannot be combined with other arguments",
                    arg
                )));
            }
            "-h" | "--help" | "-v" | "--version" => {
                return Err(CliError::new(format!(
                    "option '{}' cannot be combined with other arguments",
                    arg
                )));
            }
            "-d" | "--display" => display = true,
            "-a" | "--away" => {
                if !cfg!(windows) {
                    return Err(CliError::new("--away (-a) is only supported on Windows"));
                }
                away = true;
            }
            "-q" | "--quiet" => quiet = true,
            "--ac-only" => ac_only = true,
            "--until" => {
                i += 1;
                if i >= raw.len() {
                    return Err(CliError::new("--until requires a time argument (HH:MM)"));
                }
                if until_time.is_some() {
                    return Err(CliError::new("--until specified more than once"));
                }
                until_time = Some(parse_until_hhmm(&raw[i])?);
            }
            s if s.starts_with("--until=") => {
                if until_time.is_some() {
                    return Err(CliError::new("--until specified more than once"));
                }
                until_time = Some(parse_until_hhmm(&s["--until=".len()..])?);
            }
            "--pid" => {
                i += 1;
                if i >= raw.len() {
                    return Err(CliError::new("--pid requires a process ID"));
                }
                if watch_pid.is_some() {
                    return Err(CliError::new("--pid specified more than once"));
                }
                watch_pid = Some(parse_pid(&raw[i])?);
            }
            s if s.starts_with("--pid=") => {
                if watch_pid.is_some() {
                    return Err(CliError::new("--pid specified more than once"));
                }
                watch_pid = Some(parse_pid(&s["--pid=".len()..])?);
            }
            s if s.starts_with('-') => {
                // Support combined short flags like -dq, -da, -daq
                if s.len() > 2 && !s.starts_with("--") {
                    for ch in s[1..].chars() {
                        match ch {
                            'd' => display = true,
                            'q' => quiet = true,
                            'a' => {
                                if !cfg!(windows) {
                                    return Err(CliError::new(
                                        "--away (-a) is only supported on Windows",
                                    ));
                                }
                                away = true;
                            }
                            _ => {
                                return Err(CliError::new(format!("unknown option '{}'", arg)));
                            }
                        }
                    }
                } else {
                    return Err(CliError::new(format!("unknown option '{}'", arg)));
                }
            }
            other => {
                if duration_secs.is_some() {
                    return Err(CliError::new(format!(
                        "multiple durations specified ('{}')",
                        other
                    )));
                }
                duration_secs = Some(parse_duration_secs(other)?);
            }
        }
        i += 1;
    }

    if duration_secs.is_some() && until_time.is_some() {
        return Err(CliError::new("--until cannot be combined with a duration"));
    }

    let has_mode_flag = display || away || ac_only;
    let has_explicit_setting =
        has_on || duration_secs.is_some() || until_time.is_some() || watch_pid.is_some();

    if !has_explicit_setting && !has_mode_flag {
        // Only `-q` was passed: quiet toggle
        return Ok(Action::Toggle { quiet });
    }

    let timing = if let Some(secs) = duration_secs {
        TimingSpec::DurationSecs(secs)
    } else if let Some(until) = until_time {
        TimingSpec::Until(until)
    } else {
        TimingSpec::Indefinite
    };

    Ok(Action::StartOrUpdate(StartSettings {
        timing,
        watch_pid,
        ac_only,
        display,
        away,
        quiet,
        flags_only: !has_explicit_setting && has_mode_flag,
    }))
}

fn parse_foreground_args(before: &[String], after: &[String]) -> Result<Action, CliError> {
    if after.is_empty() {
        return Err(CliError::new("expected a command after '--'"));
    }

    let mut display = false;
    let mut away = false;
    let mut quiet = false;

    let mut duration_secs = None;
    for arg in before {
        match arg.as_str() {
            "-d" | "--display" => display = true,
            "-a" | "--away" => {
                if !cfg!(windows) {
                    return Err(CliError::new("--away (-a) is only supported on Windows"));
                }
                away = true;
            }
            "-q" | "--quiet" => quiet = true,
            s if s.starts_with('-') && s.len() > 2 && !s.starts_with("--") => {
                for ch in s[1..].chars() {
                    match ch {
                        'd' => display = true,
                        'q' => quiet = true,
                        'a' => {
                            if !cfg!(windows) {
                                return Err(CliError::new(
                                    "--away (-a) is only supported on Windows",
                                ));
                            }
                            away = true;
                        }
                        _ => {
                            return Err(CliError::new(format!(
                                "invalid option '{}' before '--'",
                                arg
                            )));
                        }
                    }
                }
            }
            s if !s.starts_with('-') && duration_secs.is_none() => {
                duration_secs = Some(parse_duration_secs(s)?);
            }
            other => {
                return Err(CliError::new(format!(
                    "argument '{}' is not allowed before '--'",
                    other
                )));
            }
        }
    }

    Ok(Action::RunForeground(RunCommandArgs {
        duration_secs,
        display,
        away,
        quiet,
        program: after[0].clone(),
        args: after[1..].to_vec(),
    }))
}

fn parse_worker_args(args: &[String]) -> Result<Action, CliError> {
    let mut started_unix: Option<u64> = None;
    let mut deadline_unix: Option<u64> = None;
    let mut watch_pid: Option<u32> = None;
    let mut ac_only = false;
    let mut display = false;
    let mut away = false;
    let mut replace = false;
    let mut ready_token: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--started" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| CliError::new("missing --started value"))?;
                started_unix = Some(
                    v.parse::<u64>()
                        .map_err(|_| CliError::new("invalid --started value"))?,
                );
            }
            "--deadline" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| CliError::new("missing --deadline value"))?;
                deadline_unix = Some(
                    v.parse::<u64>()
                        .map_err(|_| CliError::new("invalid --deadline value"))?,
                );
            }
            "--pid" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| CliError::new("missing --pid value"))?;
                watch_pid = Some(parse_pid(v)?);
            }
            "--display" => display = true,
            "--away" => away = true,
            "--ac-only" => ac_only = true,
            "--replace" => replace = true,
            "--ready" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| CliError::new("missing --ready value"))?;
                ready_token = Some(v.clone());
            }
            other => {
                return Err(CliError::new(format!("unknown worker arg '{}'", other)));
            }
        }
        i += 1;
    }

    Ok(Action::InternalWorker(WorkerArgs {
        started_unix: started_unix.ok_or_else(|| CliError::new("missing --started"))?,
        deadline_unix,
        watch_pid,
        ac_only,
        display,
        away,
        replace,
        ready_token: ready_token.ok_or_else(|| CliError::new("missing --ready"))?,
    }))
}

pub fn parse_pid(s: &str) -> Result<u32, CliError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CliError::new(format!("invalid process ID '{}'", s)));
    }
    let pid = s
        .parse::<u32>()
        .map_err(|_| CliError::new(format!("invalid process ID '{}'", s)))?;
    if pid == 0 {
        return Err(CliError::new("process ID must be greater than 0"));
    }
    Ok(pid)
}

pub fn parse_until_hhmm(s: &str) -> Result<LocalClockTime, CliError> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 {
        return Err(CliError::new(format!(
            "invalid --until time '{}': expected HH:MM (24-hour local time)",
            s
        )));
    }
    let (h_str, m_str) = (parts[0], parts[1]);
    if h_str.is_empty()
        || h_str.len() > 2
        || m_str.len() != 2
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(CliError::new(format!(
            "invalid --until time '{}': expected HH:MM (24-hour local time)",
            s
        )));
    }
    let hour: u8 = h_str
        .parse()
        .map_err(|_| CliError::new(format!("invalid hour in '{}'", s)))?;
    let minute: u8 = m_str
        .parse()
        .map_err(|_| CliError::new(format!("invalid minute in '{}'", s)))?;
    if hour > 23 || minute > 59 {
        return Err(CliError::new(format!(
            "invalid --until time '{}': hour must be 00-23 and minute 00-59",
            s
        )));
    }
    Ok(LocalClockTime { hour, minute })
}

/// Parses durations such as `2h`, `90m`, `1h30m`, `45`, `1.5h`, `30s`, `2d`.
/// Bare numbers are interpreted as minutes.
pub fn parse_duration_secs(input: &str) -> Result<u64, CliError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(CliError::new("duration cannot be empty"));
    }
    if s.starts_with('-') || s.starts_with('+') {
        return Err(CliError::new(format!("invalid duration '{}'", input)));
    }

    // Bare number (integer or decimal) = minutes
    if s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        let mins = parse_positive_decimal(s, input)?;
        return finalize_duration_secs(mins * 60.0, input);
    }

    // Compound or single unit duration: <num><unit> repeated, strictly descending units (d > h > m > s)
    let bytes = s.as_bytes();
    let mut pos = 0;
    let mut total_secs: f64 = 0.0;
    let mut last_rank: u8 = 5;
    let mut parts_count = 0u32;

    while pos < bytes.len() {
        let num_start = pos;
        let mut dot_count = 0u32;
        let mut digit_count = 0u32;
        while pos < bytes.len() && (bytes[pos].is_ascii_digit() || bytes[pos] == b'.') {
            if bytes[pos] == b'.' {
                dot_count += 1;
            } else {
                digit_count += 1;
            }
            pos += 1;
        }
        if digit_count == 0 || dot_count > 1 {
            return Err(CliError::new(format!("invalid duration '{}'", input)));
        }
        let num_str = &s[num_start..pos];
        if pos >= bytes.len() {
            return Err(CliError::new(format!(
                "invalid duration '{}': missing unit",
                input
            )));
        }

        let unit = (bytes[pos] as char).to_ascii_lowercase();
        pos += 1;

        let (multiplier, rank) = match unit {
            'd' => (86_400.0, 4u8),
            'h' => (3_600.0, 3u8),
            'm' => (60.0, 2u8),
            's' => (1.0, 1u8),
            _ => {
                return Err(CliError::new(format!(
                    "invalid duration '{}': unknown unit '{}'",
                    input, unit
                )));
            }
        };

        if rank >= last_rank {
            return Err(CliError::new(format!(
                "invalid duration '{}': units must appear in descending order without duplicates",
                input
            )));
        }
        // Only allow decimal on a single-component duration (e.g. 1.5h, 0.5m)
        if dot_count > 0 && (parts_count > 0 || pos < bytes.len()) {
            return Err(CliError::new(format!(
                "invalid duration '{}': decimals cannot be mixed in compound durations",
                input
            )));
        }

        let val: f64 = num_str
            .parse()
            .map_err(|_| CliError::new(format!("invalid duration '{}'", input)))?;
        if !val.is_finite() || val < 0.0 {
            return Err(CliError::new(format!("invalid duration '{}'", input)));
        }
        total_secs += val * multiplier;
        last_rank = rank;
        parts_count += 1;
    }

    finalize_duration_secs(total_secs, input)
}

fn parse_positive_decimal(s: &str, original: &str) -> Result<f64, CliError> {
    let dots = s.bytes().filter(|&b| b == b'.').count();
    let digits = s.bytes().filter(|b| b.is_ascii_digit()).count();
    if dots > 1 || digits == 0 {
        return Err(CliError::new(format!("invalid duration '{}'", original)));
    }
    let val: f64 = s
        .parse()
        .map_err(|_| CliError::new(format!("invalid duration '{}'", original)))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(CliError::new(format!(
            "duration must be greater than zero: '{}'",
            original
        )));
    }
    Ok(val)
}

fn finalize_duration_secs(total_secs: f64, original: &str) -> Result<u64, CliError> {
    if !total_secs.is_finite() || total_secs <= 0.0 {
        return Err(CliError::new(format!(
            "duration must be greater than zero: '{}'",
            original
        )));
    }
    if total_secs > MAX_DURATION_SECS as f64 {
        return Err(CliError::new(format!(
            "duration '{}' exceeds maximum of 365 days",
            original
        )));
    }
    let rounded = total_secs.round() as u64;
    if rounded == 0 {
        return Err(CliError::new(format!(
            "duration '{}' is less than 1 second",
            original
        )));
    }
    if rounded > MAX_DURATION_SECS {
        return Err(CliError::new(format!(
            "duration '{}' exceeds maximum of 365 days",
            original
        )));
    }
    Ok(rounded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration_secs("2h").unwrap(), 7200);
        assert_eq!(parse_duration_secs("90m").unwrap(), 5400);
        assert_eq!(parse_duration_secs("1h30m").unwrap(), 5400);
        assert_eq!(parse_duration_secs("45").unwrap(), 2700);
        assert_eq!(parse_duration_secs("1.5h").unwrap(), 5400);
        assert_eq!(parse_duration_secs("30s").unwrap(), 30);
        assert_eq!(parse_duration_secs("1.5").unwrap(), 90);
        assert_eq!(parse_duration_secs("1d12h30m15s").unwrap(), 131_415);
        assert_eq!(parse_duration_secs("365d").unwrap(), MAX_DURATION_SECS);
        assert_eq!(parse_duration_secs("2H30M").unwrap(), 9000);
    }

    #[test]
    fn rejects_bad_durations() {
        for bad in [
            "", "0", "0s", "0m", "0h", "0.0h", "0.1s", "-5m", "+5m", "366d", "9000h", "1000000",
            "1h2h", "30m1h", "1.5h30m", "abc", "10x", "1h30", ".", "1..2h",
        ] {
            assert!(
                parse_duration_secs(bad).is_err(),
                "expected '{}' to fail",
                bad
            );
        }
    }

    #[test]
    fn parses_until() {
        assert_eq!(
            parse_until_hhmm("00:00").unwrap(),
            LocalClockTime { hour: 0, minute: 0 }
        );
        assert_eq!(
            parse_until_hhmm("9:05").unwrap(),
            LocalClockTime { hour: 9, minute: 5 }
        );
        assert_eq!(
            parse_until_hhmm("23:59").unwrap(),
            LocalClockTime {
                hour: 23,
                minute: 59
            }
        );
        for bad in ["24:00", "12:60", "12:5", "12", "12:00:00", "-1:00", "ab:cd"] {
            assert!(parse_until_hhmm(bad).is_err(), "expected '{}' to fail", bad);
        }
    }

    #[test]
    fn parses_cli_commands() {
        assert_eq!(
            parse_args(Vec::<&str>::new()).unwrap(),
            Action::Toggle { quiet: false }
        );
        assert_eq!(parse_args(["-q"]).unwrap(), Action::Toggle { quiet: true });
        assert_eq!(parse_args(["off"]).unwrap(), Action::Off { quiet: false });
        assert_eq!(
            parse_args(["off", "-q"]).unwrap(),
            Action::Off { quiet: true }
        );
        assert_eq!(parse_args(["status"]).unwrap(), Action::Status);
        assert_eq!(parse_args(["-h"]).unwrap(), Action::Help);
        assert_eq!(parse_args(["--help"]).unwrap(), Action::Help);
        assert_eq!(parse_args(["help"]).unwrap(), Action::Help);
        assert_eq!(parse_args(["-v"]).unwrap(), Action::Version);
        assert_eq!(parse_args(["--version"]).unwrap(), Action::Version);
        assert_eq!(parse_args(["version"]).unwrap(), Action::Version);
        assert_eq!(
            parse_args(["uninstall"]).unwrap(),
            Action::Uninstall { quiet: false }
        );
    }

    #[test]
    fn parses_start_and_update_modes() {
        let act = parse_args(["on"]).unwrap();
        assert_eq!(
            act,
            Action::StartOrUpdate(StartSettings {
                timing: TimingSpec::Indefinite,
                watch_pid: None,
                display: false,
                away: false,
                quiet: false,
                ac_only: false,
                flags_only: false,
            })
        );

        let act = parse_args(["-d"]).unwrap();
        assert_eq!(
            act,
            Action::StartOrUpdate(StartSettings {
                timing: TimingSpec::Indefinite,
                watch_pid: None,
                display: true,
                away: false,
                quiet: false,
                ac_only: false,
                flags_only: true,
            })
        );

        let act = parse_args(["1h30m", "-d", "--pid", "42"]).unwrap();
        assert_eq!(
            act,
            Action::StartOrUpdate(StartSettings {
                timing: TimingSpec::DurationSecs(5400),
                watch_pid: Some(42),
                display: true,
                away: false,
                quiet: false,
                ac_only: false,
                flags_only: false,
            })
        );

        let act = parse_args(["--until=18:30", "--pid=99"]).unwrap();
        assert_eq!(
            act,
            Action::StartOrUpdate(StartSettings {
                timing: TimingSpec::Until(LocalClockTime {
                    hour: 18,
                    minute: 30
                }),
                watch_pid: Some(99),
                display: false,
                away: false,
                quiet: false,
                ac_only: false,
                flags_only: false,
            })
        );
    }

    #[test]
    fn parses_foreground_command() {
        let act = parse_args(["-d", "--", "echo", "hello", "-n"]).unwrap();
        assert_eq!(
            act,
            Action::RunForeground(RunCommandArgs {
                duration_secs: None,
                display: true,
                away: false,
                quiet: false,
                program: "echo".to_string(),
                args: vec!["hello".to_string(), "-n".to_string()],
            })
        );
    }

    #[test]
    fn rejects_bad_cli_combinations() {
        assert!(parse_args(["1h", "30m"]).is_err());
        assert!(parse_args(["1h", "--until", "18:00"]).is_err());
        assert!(parse_args(["--unknown"]).is_err());
        assert!(parse_args(["off", "10m"]).is_err());
        assert!(parse_args(["status", "extra"]).is_err());
        assert!(parse_args(["--"]).is_err());
        assert!(parse_args(["10m", "5m", "--", "echo", "hi"]).is_err());
        assert!(parse_args(["--pid", "0"]).is_err());
        assert!(parse_args(["--pid", "abc"]).is_err());
        assert!(parse_args(["--until"]).is_err());
        assert!(parse_args(["--pid"]).is_err());
    }
}
