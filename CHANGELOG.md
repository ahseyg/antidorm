# Changelog

## Unreleased

- Added: plain `status` counts active foreground holds without exposing command lines. Background controls and machine-readable output are unchanged.

- Added: `extend`, `doctor`, `status --short`, `status --json` and `is-active`.
- Added: `--ac-only` for background sessions and optional time limits for foreground sleep requests.
- Fixed: incomplete records no longer turn a mode change into an indefinite session. Concurrent updates are serialized, and a failed request or session write no longer stops the current worker.
- Clarified: Modern Standby timing, manual sleep and the difference between a running worker and OS enforcement.

## [0.1.1]

- Changed: Starting or updating a session now prints a short confirmation. Full details stay in `antidorm status`.
- Changed: The battery limit is mentioned at start only while the computer runs on battery.
- Changed: The Windows binary no longer needs the Visual C++ Redistributable.

## [0.1.0]

- Added: Cross-platform keep-awake CLI (`antidorm`) with Windows (`PowerCreateRequest`/`PowerSetRequest`), experimental Linux (`systemd-inhibit`), and experimental macOS (`caffeinate`) backends.
- Added: Toggle, timed durations (`2h`, `90m`, `1h30m`, `45`, `1.5h`, `30s`, `2d`), `on`, `off`, `--until HH:MM`, `--pid N`, `-d`/`--display`, `-a`/`--away` (Windows), `-q`/`--quiet`, and foreground `-- <command>` wrapper.
- Added: Live `status` reporting (OS request verification, elapsed/remaining time, watched PID, power source, last standby event, and platform warnings).
- Added: OS-object single-instance coordination (Windows named mutex/events; Unix `flock` + `SIGTERM`), `ANTIDORM_STATE_DIR` / `ANTIDORM_INSTANCE` overrides, and `antidorm uninstall`.
- Added: Install scripts (`install.ps1`, `install.sh`), integration tests, and GitHub Actions CI/release workflows.
