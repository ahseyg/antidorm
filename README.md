![antidorm: keeps your computer awake](docs/assets/banner.png)

# antidorm

[![CI](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml/badge.svg)](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml)

A small command line tool that keeps your computer awake for as long as you ask: during a long download, a build, a render or a remote session. When the time is up, your normal sleep settings apply again.

- One small binary, no admin rights, no settings to change back afterwards.
- Runs in the background, so the terminal is free right away.
- About 1 MB of private memory and no measurable CPU while active (measured on Windows 11).

![Real output of antidorm 2h, antidorm -d and antidorm off](docs/assets/session.png)

> **Status:** Made for and used on Windows 11. Linux and macOS support is **experimental**: nobody has tried it on a real computer yet. The CI badge only covers automated builds and tests.

[Türkçe README](README.tr.md)

## Install

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/ahseyg/antidorm/main/install.ps1 | iex
```

Installs to `%LOCALAPPDATA%\Programs\antidorm` and adds it to your user `PATH`. Open a new terminal afterwards.

**Linux x64 / macOS Apple Silicon (experimental):**

```sh
curl -fsSL https://raw.githubusercontent.com/ahseyg/antidorm/main/install.sh | sh
```

Installs to `~/.local/bin` (add it to `PATH` if it is not already there).

**From source, with [Rust](https://rustup.rs):**

```sh
cargo install --git https://github.com/ahseyg/antidorm
```

**Check that it works:**

```sh
antidorm 1m
antidorm status    # "OS request: held" means the system accepted the request
antidorm off
```

**Update:** run `antidorm off`, then the install command again.

<details>
<summary>Install script options</summary>

Both scripts download the latest release, verify its `.sha256` checksum and accept these environment variables:

- `ANTIDORM_FROM`: path to a local binary to install instead of downloading.
- `ANTIDORM_INSTALL_DIR`: custom target directory (skips `PATH` changes).
- `ANTIDORM_REPO`: override the GitHub `owner/repo` (default `ahseyg/antidorm`).

</details>

## Usage

```sh
antidorm                    # toggle: start indefinitely if off, stop if active
antidorm 2h                 # keep awake for 2 hours (also 90m, 1h30m, 45, 1.5h, 30s, 2d)
antidorm on                 # keep awake until `antidorm off`
antidorm on 45 -d           # keep system and display awake for 45 minutes
antidorm --until 18:30      # keep awake until next local 18:30
antidorm --pid 1234         # keep awake until process 1234 exits (or deadline, whichever first)
antidorm -d -- make build   # hold awake in foreground while command runs; exits with its code
antidorm status             # show active state, live OS request check, power, last standby
antidorm off                # stop active session
antidorm uninstall          # stop session, remove state files and default install
antidorm --help             # help (`help`, `-h`, `--help`)
antidorm --version          # version (`version`, `-v`, `--version`)
```

### Status

`antidorm status` asks the operating system instead of trusting a saved file:

```text
Status:        active
Mode:          system+display
Worker PID:    2752
OS request:    held (SystemRequired,ExecutionRequired,DisplayRequired; verified live)
Started:       2026-12-27 19:29:59
Elapsed:       1s
Remaining:     1h 59m 59s (until 2026-12-27 21:29:59)
Waited PID:    none
Power source:  AC (battery 79%)
Last standby:  2026-12-27 03:51:06 (none during this session; event 506: on Modern Standby this also fires when the screen turns off)
Warnings:
  - Lid close, power button, and manual sleep always take precedence over keep-awake requests.
  - Windows Modern Standby detected: if unplugged onto battery, the OS drops power requests after at most 5 minutes.
```

### Options

- `-d`, `--display`: keep the display on as well (not yet supported on Linux).
- `-a`, `--away`: request Windows Away Mode (Windows only; warns and has no effect on Modern Standby machines).
- `-q`, `--quiet`: suppress normal output (errors still go to stderr).
- `--until HH:MM`: next local 24-hour occurrence (cannot be combined with a duration).
- `--pid N`: exit when process `N` exits (or when the deadline arrives, whichever is first).

Bare numbers are minutes (`45` -> `45m`, `1.5` -> `1m30s`). Compound durations use descending units `d`, `h`, `m`, `s` (e.g. `1h30m`), up to 365 days.

### Updating an active session

- Any command carrying settings (`2h`, `on`, `--until`, `--pid`, `-d`, `-a`) updates the running session without turning it off.
- A command with a duration, `on`, `--until`, or `--pid` replaces the full setting (mode comes from the flags on that command).
- A flags-only command (e.g. `antidorm -d`) updates the mode while keeping the current deadline and watched PID.
- Only bare `antidorm` (or `antidorm -q`) and `antidorm off` stop a session.
- Foreground `antidorm -- <cmd>` runs independently and does not disturb an active background session.

### Exit codes & environment

- Exit codes: `0` ok, `1` runtime failure, `2` bad usage.
- `ANTIDORM_STATE_DIR` and `ANTIDORM_INSTANCE` override the state directory and OS object name suffix (useful for isolated instances or testing).

## Uninstall

```sh
antidorm uninstall
```

Stops any active session, removes only `antidorm`'s own files in the state directory (and removes the directory only if empty), and, only when running from the default install directory, removes the binary (on Windows it also removes the user `PATH` entry and schedules self-deletion). If installed elsewhere (e.g. via Cargo), the binary is left untouched and its path is printed.

## How it works

Single-instance coordination and liveness use OS objects rather than trusting PID files, so a missing or corrupt `session.txt` never leaves an orphan worker. Starting a session waits for a handshake confirming the OS request is actually held. Wall-clock deadlines are rechecked at most once a minute to handle sleep/resume and clock jumps.

- **Windows:** Detached worker (`CreateProcessW` with `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, retrying without breakaway on access denied) holds a named mutex and waits on a named stop event (and optional process handle for `--pid`). Power requests use `PowerCreateRequest` / `PowerSetRequest` (`SystemRequired`, `ExecutionRequired`, optional `DisplayRequired` / `AwayModeRequired`). `status` verifies live state via a held event, reads power via `GetSystemPowerStatus`, and checks last standby via `wevtutil` (`Microsoft-Windows-Kernel-Power`, Event IDs 42 and 506). State dir: `%LOCALAPPDATA%\antidorm`.
- **Linux (experimental):** Detached worker (`setsid`) holds an `flock` lock file and spawns `systemd-inhibit --what=idle:sleep --mode=block` tied to the worker's lifetime via `PR_SET_PDEATHSIG` and a pipe. Stopping sends `SIGTERM` only while the lock is held. `--pid` uses `pidfd_open` when available. Power comes from `/sys/class/power_supply`; last standby from `journalctl -t systemd-sleep`. State dir: `$XDG_STATE_HOME/antidorm` (fallback `~/.local/state/antidorm`).
- **macOS (experimental):** Detached worker (`setsid`) holds an `flock` lock file and runs `caffeinate -i -s` (plus `-d` for display) with `-w <worker pid>`. `--pid` uses `kqueue` (`EVFILT_PROC`). Power and last standby come from `pmset`. State dir: `~/Library/Application Support/antidorm`.

## Limits

- Lid close, power button, and manual sleep always take precedence over keep-awake requests.
- **Windows Modern Standby (S0 Low Power Idle) on battery:** Windows drops power requests after at most 5 minutes. `--away` has no effect on Modern Standby.
- **Windows Event ID 506:** On Modern Standby, event 506 also fires when the screen turns off, so `status` reports it as "standby" rather than "slept".
- **Linux:** Requires `systemd-inhibit` (`systemd-logind`). Over SSH or without a login session the system may refuse the sleep lock to a normal user. Keeping the display on (`-d`/`--display`) is not supported yet.
- **Linux and macOS:** Experimental, not tried on a real computer yet.
- **Downloads:** Binaries are not code signed. If you download the `.exe` in a browser, Windows may show a SmartScreen warning. Prebuilt binaries exist only for Windows x64, Linux x64 and macOS Apple Silicon.

## License

Licensed under GPL-3.0-or-later.
