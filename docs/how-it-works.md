# How antidorm works

For people who want to read or change the code. To use antidorm you only need the [README](../README.md).

Single-instance coordination and liveness use OS objects rather than trusting PID files, so a missing or corrupt `session.txt` never leaves an orphan worker. Starting a session waits for a handshake: on Windows and Linux it confirms that the OS request is held, on macOS only that `caffeinate` started and did not exit at once. Updates are serialized. A replacement acquires its own sleep request and writes the session record before asking the old worker to exit. Failure before that signal leaves the old worker running until its normal end. If the handoff itself times out, check `antidorm status`; the old worker is never restarted automatically. Wall-clock deadlines are rechecked at least once a minute to handle sleep/resume and clock jumps.

`status` checks a worker signal on Windows or helper liveness on Unix. It reports an unknown request and deadline if the session record is incomplete. With missing session data, Unix can fall back to the worker lock alone. These checks do not establish that the OS is still enforcing the request. A mode-only update requires a complete worker-written record so it cannot silently discard a deadline or watched PID.

- **Windows:** Detached worker (`CreateProcessW` with `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, retrying without breakaway on access denied) holds a named mutex and waits on a named stop event (and optional process handle for `--pid`). Power requests use `PowerCreateRequest` / `PowerSetRequest` (`SystemRequired`, `ExecutionRequired`, optional `DisplayRequired` / `AwayModeRequired`). `status` verifies live state via a held event, reads power via `GetSystemPowerStatus`, and checks last standby via `wevtutil` (`Microsoft-Windows-Kernel-Power`, Event IDs 42 and 506). State dir: `%LOCALAPPDATA%\antidorm`.
- **Linux (experimental):** Detached worker (`setsid`) holds an `flock` lock file and spawns `systemd-inhibit --what=idle:sleep --mode=block` tied to the worker's lifetime via `PR_SET_PDEATHSIG` and a pipe. Stopping sends `SIGTERM` only while the lock is held. `--pid` uses `pidfd_open` when available. Power comes from `/sys/class/power_supply`; last standby from `journalctl -t systemd-sleep`. State dir: `$XDG_STATE_HOME/antidorm` (fallback `~/.local/state/antidorm`).
- **macOS (experimental):** Detached worker (`setsid`) holds an `flock` lock file and runs `caffeinate -i -s` (plus `-d` for display) with `-w <worker pid>`. `--pid` uses `kqueue` (`EVFILT_PROC`). Power and last standby come from `pmset`. State dir: `~/Library/Application Support/antidorm`.

## When a hold ends

A timed foreground command waits for its child on a scoped thread. The original thread releases the request on timeout or child exit, then returns the child’s actual exit code. No deadline signal is sent to the child. Untimed commands do not need a second thread.

Plain `status` counts foreground holds, not running children. Each hold owns an exclusive lock on an empty file. The file becomes visible only after locking. Shared probes ignore one another and remove unlocked markers left by a crash. No command line is recorded. This count is best effort: if the state directory is unavailable, the command still runs with its power request. `off` never stops foreground commands.

Background sessions only sample power periodically if `--ac-only` is set. They require confirmed AC before replacing a worker and again at startup. A battery or unknown reading ends the session; reconnecting does not restart it. Checks run about every five seconds, not on a hardware interrupt. Mode-only updates and `extend` keep the policy. An explicit new timer replaces it. See [idle measurements](benchmarks.md) for the default mode.

## Isolated instances

`ANTIDORM_STATE_DIR` changes the state directory and `ANTIDORM_INSTANCE` adds a suffix to the lock and OS object names. The integration tests set both, so they never touch a running session. On GitHub the Linux tests run with `sudo`, because logind gives a normal user no sleep lock without a login session.
