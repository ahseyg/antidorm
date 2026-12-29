use crate::platform::{self, PowerSource, StandbyEvent};
use crate::state::{read_complete_session, SessionInfo, StateContext};
use crate::time_util::{format_duration_human, format_local_timestamp, now_unix};

/// Short confirmation after a start or update. Details stay in `antidorm status`.
pub fn print_start_summary(ctx: &StateContext) {
    let live = platform::query_live_status(ctx);
    let session = match read_complete_session(ctx) {
        Some(s) if live.active && live.request_held => s,
        // Something is off: show everything instead of a reassuring summary.
        _ => return print_status(ctx),
    };

    for line in start_summary_lines(&session, now_unix()) {
        out!("{}", line);
    }
    if let Some(warning) = platform::battery_warning(&platform::query_power_source()) {
        out!("{}", warning);
    }
}

fn start_summary_lines(s: &SessionInfo, now: u64) -> Vec<String> {
    let scope = if s.display {
        "the computer and the screen stay on"
    } else {
        "the computer stays awake, the screen may turn off"
    };

    let deadline = s.deadline_unix.map(|dl| {
        let left = dl.saturating_sub(now);
        let stamp = format_local_timestamp(dl);
        // "YYYY-MM-DD HH:MM:SS": the time is enough within a day.
        let at = if left < 86_400 {
            stamp.get(11..16)
        } else {
            stamp.get(..16)
        };
        format!(
            "in {} (at {})",
            format_duration_human(left),
            at.unwrap_or(&stamp)
        )
    });
    let ends = match (deadline, s.watch_pid) {
        (Some(d), Some(pid)) => format!("{}, or when process {} exits", d, pid),
        (Some(d), None) => d,
        (None, Some(pid)) => format!("when process {} exits", pid),
        (None, None) => "when you run `antidorm off`".to_string(),
    };

    let ends = if s.ac_only {
        format!("{ends}, or when AC power is lost or unknown")
    } else {
        ends
    };
    vec![
        format!("antidorm is on: {}.", scope),
        format!("Ends: {}.", ends),
        "Stop: `antidorm off`   Details: `antidorm status`".to_string(),
    ]
}

pub fn print_short(ctx: &StateContext) {
    if !platform::query_live_status(ctx).active {
        out!("off");
        return;
    }
    let Some(s) = read_complete_session(ctx) else {
        out!("active (details unknown)");
        return;
    };
    let time = s.deadline_unix.map(|end| {
        let left = format_duration_human(end.saturating_sub(now_unix()));
        format!("{left} left")
    });
    let policy = if s.ac_only { " (AC only)" } else { "" };
    match (time, s.watch_pid) {
        (Some(t), Some(pid)) => out!("active: {t} or until PID {pid} exits{policy}"),
        (Some(t), None) => out!("active: {t}{policy}"),
        (None, Some(pid)) => out!("active until PID {pid} exits{policy}"),
        (None, None) => out!("active until off{policy}"),
    }
}

pub fn print_json(ctx: &StateContext) {
    let live = platform::query_live_status(ctx);
    let session = read_complete_session(ctx).filter(|_| live.active);
    let power = match platform::query_power_source() {
        PowerSource::Ac { .. } => "ac",
        PowerSource::Battery { .. } => "battery",
        PowerSource::Unknown => "unknown",
    };
    let timing = match &session {
        None if !live.active => "off",
        None => "unknown",
        Some(s) if s.deadline_unix.is_some() => "timed",
        Some(s) if s.watch_pid.is_some() => "process",
        Some(_) => "indefinite",
    };
    let remaining = session
        .as_ref()
        .and_then(|s| s.deadline_unix)
        .map(|end| end.saturating_sub(now_unix()));
    let pid = session.as_ref().and_then(|s| s.watch_pid);
    let display = session.as_ref().map(|s| s.display);
    let acquired = match &session {
        None if !live.active => "false",
        Some(_) if live.request_held => "true",
        _ => "null",
    };
    // Only fixed labels, booleans, unsigned numbers and null; no external strings.
    out!(
        concat!(
            r#"{{"active":{},"timing":"{}","display":{},"remaining_seconds":{},"#,
            r#""ac_only":{},"power_source":"{}","watch_pid":{},"request_acquired":{}}}"#
        ),
        live.active,
        timing,
        display.map_or_else(|| "null".to_string(), |v| v.to_string()),
        remaining.map_or_else(|| "null".to_string(), |v| v.to_string()),
        session
            .as_ref()
            .map_or_else(|| "null".to_string(), |s| s.ac_only.to_string()),
        power,
        pid.map_or_else(|| "null".to_string(), |v| v.to_string()),
        acquired
    );
}

pub fn print_doctor(ctx: &StateContext) {
    print_details(ctx, true);
}

pub fn print_status(ctx: &StateContext) {
    print_details(ctx, false);
    let count = crate::foreground::count(ctx);
    if count > 0 {
        let noun = if count == 1 { "hold" } else { "holds" };
        out!("Foreground:    {} active sleep {}", count, noun);
    }
}

fn print_details(ctx: &StateContext, diagnostics: bool) {
    let live = platform::query_live_status(ctx);
    let power = platform::query_power_source();
    let standby = platform::query_last_standby();

    if diagnostics {
        out!("Platform:      {}", std::env::consts::OS);
        platform::print_diagnostics(&power);
    }

    if !live.active {
        out!("Status:        off");
        out!("Power source:  {}", format_power_source(&power));
        out!("Last standby:  {}", format_standby_off(&standby));
        if diagnostics {
            print_warnings(&power, false);
        }
        return;
    }

    let session = read_complete_session(ctx);
    let now = now_unix();

    out!("Status:        active");

    if let Some(ref s) = session {
        let mut mode = if s.display {
            "system+display".to_string()
        } else {
            "system".to_string()
        };
        if s.ac_only {
            mode.push_str(" (AC only)");
        }
        if s.away {
            mode.push_str(" (away mode)");
        }
        out!("Mode:          {}", mode);
        out!("Worker PID:    {}", s.pid);

        if live.request_held && !s.requests.is_empty() {
            out!(
                "OS request:    requested ({}; enforcement unverified)",
                s.requests
            );
        } else {
            out!("OS request:    unknown (no live request confirmation)");
        }

        out!("Started:       {}", format_local_timestamp(s.started_unix));
        let elapsed = now.saturating_sub(s.started_unix);
        out!("Elapsed:       {}", format_duration_human(elapsed));

        match s.deadline_unix {
            Some(dl) => {
                let rem = dl.saturating_sub(now);
                out!(
                    "Remaining:     {} (until {})",
                    format_duration_human(rem),
                    format_local_timestamp(dl)
                );
            }
            None => {
                out!("Remaining:     until off");
            }
        }

        match s.watch_pid {
            Some(wp) => {
                let state = if platform::process_exists(wp) {
                    "running"
                } else {
                    "exited"
                };
                out!("Waited PID:    {} ({})", wp, state);
            }
            None => {
                out!("Waited PID:    none");
            }
        }
    } else {
        out!("Mode:          unknown (session file missing or unreadable)");
        if let Some(pid) = live.worker_pid {
            out!("Worker PID:    {}", pid);
        } else {
            out!("Worker PID:    unknown");
        }
        out!("OS request:    unknown (session data unavailable)");
        out!("Started:       unknown");
        out!("Elapsed:       unknown");
        out!("Remaining:     unknown");
        out!("Waited PID:    unknown");
    }

    out!("Power source:  {}", format_power_source(&power));
    out!(
        "Last standby:  {}",
        format_standby_active(&standby, session.as_ref().map(|s| s.started_unix))
    );

    print_warnings(&power, session.as_ref().is_some_and(|s| s.away));
}

fn print_warnings(power: &PowerSource, away: bool) {
    let warnings = platform::platform_warnings(power, away);
    if !warnings.is_empty() {
        out!("Warnings:");
        for w in warnings {
            out!("  - {}", w);
        }
    }
}

fn format_power_source(ps: &PowerSource) -> String {
    match ps {
        PowerSource::Ac {
            battery_percent: Some(pct),
            charging: true,
        } => format!("AC (charging, battery {}%)", pct),
        PowerSource::Ac {
            battery_percent: Some(pct),
            charging: false,
        } => format!("AC (battery {}%)", pct),
        PowerSource::Ac {
            battery_percent: None,
            ..
        } => "AC".to_string(),
        PowerSource::Battery {
            battery_percent: Some(pct),
        } => format!("battery {}%", pct),
        PowerSource::Battery {
            battery_percent: None,
        } => "battery".to_string(),
        PowerSource::Unknown => "unknown".to_string(),
    }
}

fn format_standby_off(ev: &StandbyEvent) -> String {
    match ev {
        StandbyEvent::Recorded { unix_secs, note } => {
            let ts = format_local_timestamp(*unix_secs);
            match note {
                Some(n) => format!("{} ({})", ts, n),
                None => ts,
            }
        }
        StandbyEvent::NoneRecorded => "none recorded".to_string(),
        StandbyEvent::Unknown => "unknown".to_string(),
    }
}

fn format_standby_active(ev: &StandbyEvent, started_unix: Option<u64>) -> String {
    match ev {
        StandbyEvent::Recorded { unix_secs, note } => {
            let ts = format_local_timestamp(*unix_secs);
            let during = match started_unix {
                Some(start) if *unix_secs >= start => "standby occurred during this session",
                Some(_) => "none during this session",
                None => "session start unknown",
            };
            match note {
                Some(n) => format!("{} ({}; {})", ts, during, n),
                None => format!("{} ({})", ts, during),
            }
        }
        StandbyEvent::NoneRecorded => "none recorded (none during this session)".to_string(),
        StandbyEvent::Unknown => "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(deadline_unix: Option<u64>, watch_pid: Option<u32>, display: bool) -> SessionInfo {
        SessionInfo {
            pid: 1,
            inhibitor_pid: None,
            started_unix: 1_800_000_000,
            deadline_unix,
            watch_pid,
            display,
            away: false,
            ac_only: false,
            requests: String::new(),
        }
    }

    #[test]
    fn start_summary_is_short_and_names_the_end() {
        let now = 1_800_000_000;

        let timed = start_summary_lines(&session(Some(now + 1800), None, false), now);
        assert_eq!(timed.len(), 3);
        assert!(timed[0].contains("screen may turn off"));
        assert!(timed[1].starts_with("Ends: in 30m (at "), "{}", timed[1]);
        assert_eq!(timed[1].len(), "Ends: in 30m (at 00:00).".len());

        let days = start_summary_lines(&session(Some(now + 2 * 86_400), None, false), now);
        assert_eq!(days[1].len(), "Ends: in 2d (at 2027-01-01 00:00).".len());

        let open = start_summary_lines(&session(None, None, true), now);
        assert!(open[0].contains("screen stay on"));
        assert_eq!(open[1], "Ends: when you run `antidorm off`.");

        let pid = start_summary_lines(&session(None, Some(42), false), now);
        assert_eq!(pid[1], "Ends: when process 42 exits.");

        let both = start_summary_lines(&session(Some(now + 60), Some(42), false), now);
        assert!(both[1].ends_with("or when process 42 exits."));
    }
}
