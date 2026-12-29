![antidorm: keeps your computer awake](docs/assets/banner.png)

# antidorm

[![CI](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml/badge.svg)](https://github.com/ahseyg/antidorm/actions/workflows/ci.yml) · **English** · [Türkçe](README.tr.md)

**Keep your computer awake until the job is done.**

Start a download, build or render without changing your power plan. One small executable, no administrator rights and no simulated mouse movements.

```sh
antidorm 2h                # Close the terminal; the timer keeps running
antidorm -- cargo build    # Or stay awake just for this command
antidorm status            # Check the background timer
antidorm off               # End it early
```

On Windows 11 the idle worker used **1.10–1.19 MiB of private memory** in [one measured run](docs/benchmarks.md).

![Real output of antidorm 2h, antidorm -d and antidorm off](docs/assets/session.png)

> Made for and used on **Windows 11**. Linux and macOS versions exist but nobody has tried them on a real computer yet; only automated builds and tests cover them.

## Install

> **Version note:** The installers below fetch the latest release. Version 0.1.1 does not include `extend`, `doctor`, `is-active`, `status --short`, `status --json`, `--ac-only` or timed foreground commands and foreground counts. To try these from this checkout, run `cargo build --release --locked` and use the executable in `target/release`.

**Prefer a portable download?** Open [Releases](https://github.com/ahseyg/antidorm/releases), pick your platform and compare its SHA-256 with the matching `.sha256` file. On Windows, use `Get-FileHash` on the downloaded file. Rename the Windows binary to `antidorm.exe` and run `./antidorm.exe 2h` from that folder. No installer required.

**Windows x64**, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/ahseyg/antidorm/main/install.ps1 | iex
```

**Linux x64 or macOS on Apple Silicon** (experimental):

```sh
curl -fsSL https://raw.githubusercontent.com/ahseyg/antidorm/main/install.sh | sh
```

Open a new terminal and try it:

```sh
antidorm 1m
antidorm status    # is it on, and when does it end
antidorm off       # stop now
```

To update, run `antidorm off`, then the install command again. To remove it, run `antidorm uninstall`.

Build the public source with [Rust](https://rustup.rs): `cargo install --locked --git https://github.com/ahseyg/antidorm`

## Use

| I want to stay awake... | Command |
|---|---|
| for two hours | `antidorm 2h` |
| for 45 minutes, screen on too | `antidorm 45 -d` |
| until 18:30 | `antidorm --until 18:30` |
| until I stop it | `antidorm on` |
| until a program that is already running closes | `antidorm --pid 1234` |
| while a command runs | `antidorm -- cargo build` |

It runs in the background and `antidorm off` stops it. `antidorm` alone switches it off if it is on, and on (until you stop it) if it is off.

- Durations look like `30s`, `45`, `90m`, `1.5h`, `1h30m` or `2d`. A plain number means minutes.
- The screen may turn off unless you add `-d`.
- While it is on, `antidorm -d` keeps the end time and also keeps the screen on. `antidorm 3h` starts over with three hours from now, so add `-d` again if you want the screen on.
- `antidorm extend 30m` adds 30 minutes to a running timer, preserving display mode and any watched process. It requires a deadline and allows at most 365 days remaining.
- `antidorm 8h --ac-only` starts only on confirmed AC power. It rechecks about every five seconds and ends the background hold on battery or an unknown reading. It never suspends the computer or stops the watched program. `extend` preserves this option; repeat it when setting a new duration.

### Running a command

- `antidorm -- <command>` stays in the terminal, ends with the command and returns its exit code. Plain `status` counts active foreground holds without showing commands or arguments. `off`, `is-active`, `status --short` and `status --json` only concern the background session. On Windows, write `npm.cmd` instead of `npm`; the same goes for other `.cmd` and `.bat` commands.
- `antidorm 4h -- python train.py` releases the sleep request when the command exits or four hours pass, whichever comes first. It never stops the command at the deadline and still returns its exit code.

### Status and diagnostics

- `antidorm status --short` prints one line. `antidorm is-active` is silent: 0 for a running background worker, 1 when off. Neither checks OS enforcement.
- `antidorm doctor` checks the background session and platform limits without starting a session. Windows shows Modern Standby support and active plan timeouts for the current power source. Linux and macOS check the helper on PATH, not permission to prevent sleep.
- `antidorm status --json` prints one object for the background session. `timing` is `off`, `timed`, `process`, `indefinite` or `unknown`. `remaining_seconds`, `watch_pid` and `display` are `null` when unavailable. `request_acquired` reports a live signal, not OS enforcement; `null` means unconfirmed.

## Why antidorm?

- **Instead of changing power settings:** the request expires without a setting to restore.
- **Already use PowerToys Awake?** Keep it if you prefer a tray icon. Antidorm is a standalone command for terminal users.
- **Already use caffeinate?** The main difference is managing a background timer from another terminal. `antidorm -- cargo build` is a separate foreground operation; its lifetime is tied to that command.

## Limits

- Do not rely on antidorm to override lid, power button or manual sleep actions. On Linux, [systemd sleep locks](https://man7.org/linux/man-pages/man1/systemd-inhibit.1.html) may also block manual sleep, depending on the desktop and permissions.
- **Windows Modern Standby on battery:** Windows ends system and execution requests [5 minutes after the system sleep timeout expires](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-powersetrequest), not 5 minutes after you start antidorm. Plug in for long tasks.
- **Linux:** needs systemd. `-d` does not work yet. Over SSH, or from cron or a service, the system may not let antidorm keep it awake; antidorm then prints an error.
- The files are not code signed, so Windows may warn you if you download the `.exe` in a browser.

## More

<details>
<summary>All options and exit codes</summary>

- `-d`, `--display`: keep the screen on as well (not on Linux yet).
- `-a`, `--away`: ask for Windows Away Mode (Windows only, no effect with Modern Standby).
- `-q`, `--quiet`: print errors only.
- `--until HH:MM`: the next time the clock shows this, 24-hour format. Cannot be combined with a duration.
- `--pid N`: stop when process `N` ends. With a duration or `--until`, whichever comes first.
- `--ac-only`: require AC power for a background session.
- `antidorm help` and `antidorm version`.

Durations go up to 365 days. Exit codes: `0` ok, `1` something failed, `2` wrong usage. `is-active` also returns `1` when off. Foreground commands return the child’s exit code.

</details>

<details>
<summary>Full output of antidorm status</summary>

Example from the development branch. The worker or helper is running. This does not prove the OS still honors the request.

```text
Status:        active
Mode:          system+display
Worker PID:    2752
OS request:    requested (SystemRequired,ExecutionRequired,DisplayRequired; enforcement unverified)
Started:       2026-12-27 19:29:59
Elapsed:       1s
Remaining:     1h 59m 59s (until 2026-12-27 21:29:59)
Waited PID:    none
Power source:  AC (battery 79%)
Last standby:  2026-12-27 03:51:06 (none during this session; event 506: on Modern Standby this also fires when the screen turns off)
Warnings:
  - Closing the lid, pressing the power button or choosing Sleep may override the request.
  - Modern Standby: on battery, Windows ends system and execution requests 5 minutes after the system sleep timeout expires.
```

</details>

<details>
<summary>Where it installs, and script options</summary>

On Windows the script installs to `%LOCALAPPDATA%\Programs\antidorm` and adds that folder to your user `PATH`. On Linux and macOS it installs to `~/.local/bin` and tells you if that folder is not in your `PATH`. Both scripts check the download against its SHA-256 file.

Environment variables for the scripts:

- `ANTIDORM_INSTALL_DIR`: install to another folder and leave `PATH` alone.
- `ANTIDORM_FROM`: install this local file instead of downloading.
- `ANTIDORM_REPO`: download from another GitHub `owner/repo`.

`antidorm uninstall` deletes the program only from the default folder. If you installed it elsewhere, it prints the path and you delete the file yourself.

</details>

[How it works](docs/how-it-works.md) · [Changelog](CHANGELOG.md) · [GPL-3.0-or-later](LICENSE)
