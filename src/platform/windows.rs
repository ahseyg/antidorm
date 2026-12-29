use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE, INVALID_HANDLE_VALUE, LPARAM,
    WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Power::{
    GetPwrCapabilities, GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest,
    PowerRequestAwayModeRequired, PowerRequestDisplayRequired, PowerRequestExecutionRequired,
    PowerRequestSystemRequired, PowerSetRequest, POWER_REQUEST_TYPE, SYSTEM_POWER_CAPABILITIES,
    SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows_sys::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateProcessW, OpenEventW, OpenMutexW, OpenProcess, ReleaseMutex,
    ResetEvent, SetEvent, TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    EVENT_MODIFY_STATE, INFINITE, MUTEX_MODIFY_STATE, POWER_REQUEST_CONTEXT_SIMPLE_STRING,
    PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, REASON_CONTEXT, REASON_CONTEXT_0, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::cli::WorkerArgs;
use crate::platform::{
    run_command_with_timeout, LiveStatus, PowerSource, SpawnRequest, StandbyEvent,
};
use crate::state::{
    publish_session, read_session, remove_session_file, take_last_error, write_last_error,
    SessionInfo, StateContext,
};
use crate::time_util::{now_unix, parse_iso8601_utc_to_unix};

const SYNCHRONIZE: u32 = 0x0010_0000;
pub struct ControlLock(OwnedHandle);

impl Drop for ControlLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0.raw());
        }
    }
}

pub fn acquire_control_lock(ctx: &StateContext) -> Result<ControlLock, String> {
    let ctrl_w = to_wide(&object_name("ctrl", ctx));
    let handle =
        OwnedHandle::new(unsafe { CreateMutexW(null(), 0, ctrl_w.as_ptr()) }).ok_or_else(|| {
            format!("CreateMutexW(ctrl) failed (Win32 error {})", unsafe {
                GetLastError()
            })
        })?;
    let wait = unsafe { WaitForSingleObject(handle.raw(), 10_000) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        Ok(ControlLock(handle))
    } else if wait == WAIT_TIMEOUT {
        Err("timed out waiting for another antidorm command to finish".to_string())
    } else {
        Err(format!(
            "WaitForSingleObject(ctrl) failed (Win32 error {})",
            unsafe { GetLastError() }
        ))
    }
}

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn is_valid(h: HANDLE) -> bool {
        !h.is_null() && h != INVALID_HANDLE_VALUE
    }

    fn new(h: HANDLE) -> Option<Self> {
        if Self::is_valid(h) {
            Some(Self(h))
        } else {
            None
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if Self::is_valid(self.0) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct PowerHold {
    handle: HANDLE,
    active_requests: Vec<POWER_REQUEST_TYPE>,
    names: Vec<&'static str>,
}

impl PowerHold {
    fn acquire(display: bool, away: bool) -> Result<Self, String> {
        let mut reason = to_wide("antidorm keep-awake session");
        let ctx = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason.as_mut_ptr(),
            },
        };

        let handle = unsafe { PowerCreateRequest(&ctx) };
        if !OwnedHandle::is_valid(handle) {
            let err = unsafe { GetLastError() };
            return Err(format!("PowerCreateRequest failed (Win32 error {})", err));
        }

        let mut hold = Self {
            handle,
            active_requests: Vec::with_capacity(4),
            names: Vec::with_capacity(4),
        };

        hold.set_one(PowerRequestSystemRequired, "SystemRequired")?;
        hold.set_one(PowerRequestExecutionRequired, "ExecutionRequired")?;
        if display {
            hold.set_one(PowerRequestDisplayRequired, "DisplayRequired")?;
        }
        if away {
            hold.set_one(PowerRequestAwayModeRequired, "AwayModeRequired")?;
        }
        Ok(hold)
    }

    fn set_one(&mut self, req: POWER_REQUEST_TYPE, label: &'static str) -> Result<(), String> {
        let ok = unsafe { PowerSetRequest(self.handle, req) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "PowerSetRequest({}) failed (Win32 error {})",
                label, err
            ));
        }
        self.active_requests.push(req);
        self.names.push(label);
        Ok(())
    }

    fn requests_csv(&self) -> String {
        self.names.join(",")
    }
}

impl Drop for PowerHold {
    fn drop(&mut self) {
        for &req in self.active_requests.iter().rev() {
            unsafe {
                PowerClearRequest(self.handle, req);
            }
        }
        if OwnedHandle::is_valid(self.handle) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn object_name(kind: &str, ctx: &StateContext) -> String {
    match &ctx.instance {
        Some(inst) => format!("Local\\antidorm.{}.{}", kind, inst),
        None => format!("Local\\antidorm.{}", kind),
    }
}

fn is_modern_standby() -> Option<bool> {
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    let ok = unsafe { GetPwrCapabilities(&mut caps) };
    if ok {
        Some(caps.AoAc)
    } else {
        None
    }
}

pub fn print_diagnostics(power: &PowerSource) {
    let model = match is_modern_standby() {
        Some(true) => "supported",
        Some(false) => "not supported",
        None => "unknown",
    };
    out!("Modern Standby: {}", model);
    let (sleep, display) = plan_timeouts(power);
    out!("Sleep timeout:  {}", timeout_label(sleep));
    out!("Display timeout: {}", timeout_label(display));
}

fn timeout_label(seconds: Option<u32>) -> String {
    match seconds {
        None => "unknown".to_string(),
        Some(0) => "never".to_string(),
        Some(n) => crate::time_util::format_duration_human(n.into()),
    }
}

fn plan_timeouts(power: &PowerSource) -> (Option<u32>, Option<u32>) {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::System::Power::{
        PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
    };
    use windows_sys::Win32::System::SystemServices::{
        GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT, GUID_VIDEO_POWERDOWN_TIMEOUT,
        GUID_VIDEO_SUBGROUP,
    };

    let read = match power {
        PowerSource::Ac { .. } => PowerReadACValueIndex,
        PowerSource::Battery { .. } => PowerReadDCValueIndex,
        PowerSource::Unknown => return (None, None),
    };
    let mut scheme = null_mut();
    // SAFETY: Windows allocates the active scheme GUID on success. Both reads
    // borrow it synchronously before the single matching LocalFree.
    unsafe {
        if PowerGetActiveScheme(null_mut(), &mut scheme) != 0 || scheme.is_null() {
            return (None, None);
        }
        let seconds = |group, setting| {
            let mut value = 0;
            (read(null_mut(), scheme, group, setting, &mut value) == 0).then_some(value)
        };
        let sleep = seconds(&GUID_SLEEP_SUBGROUP, &GUID_STANDBY_TIMEOUT);
        let display = seconds(&GUID_VIDEO_SUBGROUP, &GUID_VIDEO_POWERDOWN_TIMEOUT);
        LocalFree(scheme.cast());
        (sleep, display)
    }
}

pub fn query_live_status(ctx: &StateContext) -> LiveStatus {
    let mutex_w = to_wide(&object_name("mutex", ctx));
    let raw = unsafe { OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, mutex_w.as_ptr()) };
    let Some(mutex_h) = OwnedHandle::new(raw) else {
        return LiveStatus {
            active: false,
            request_held: false,
            worker_pid: None,
        };
    };

    let wait = unsafe { WaitForSingleObject(mutex_h.raw(), 0) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        unsafe {
            ReleaseMutex(mutex_h.raw());
        }
        return LiveStatus {
            active: false,
            request_held: false,
            worker_pid: None,
        };
    }

    if wait != WAIT_TIMEOUT {
        return LiveStatus {
            active: false,
            request_held: false,
            worker_pid: None,
        };
    }

    // Mutex is held by a live worker; verify live held-request event.
    let held_w = to_wide(&object_name("held", ctx));
    let request_held = if let Some(held_h) =
        OwnedHandle::new(unsafe { OpenEventW(SYNCHRONIZE, 0, held_w.as_ptr()) })
    {
        unsafe { WaitForSingleObject(held_h.raw(), 0) == WAIT_OBJECT_0 }
    } else {
        false
    };

    LiveStatus {
        active: true,
        request_held,
        worker_pid: None,
    }
}

pub fn stop_worker(ctx: &StateContext) -> Result<bool, String> {
    let mutex_w = to_wide(&object_name("mutex", ctx));
    let raw = unsafe { OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, mutex_w.as_ptr()) };
    let Some(mutex_h) = OwnedHandle::new(raw) else {
        remove_session_file(ctx);
        return Ok(false);
    };

    let check = unsafe { WaitForSingleObject(mutex_h.raw(), 0) };
    if check == WAIT_OBJECT_0 || check == WAIT_ABANDONED {
        unsafe {
            ReleaseMutex(mutex_h.raw());
        }
        remove_session_file(ctx);
        return Ok(false);
    }

    let stop_w = to_wide(&object_name("stop", ctx));
    if let Some(stop_h) =
        OwnedHandle::new(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, stop_w.as_ptr()) })
    {
        unsafe {
            SetEvent(stop_h.raw());
        }
    }

    let wait = unsafe { WaitForSingleObject(mutex_h.raw(), 5_000) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        unsafe {
            ReleaseMutex(mutex_h.raw());
        }
        remove_session_file(ctx);
        Ok(true)
    } else {
        Err("timed out waiting for background worker to stop".to_string())
    }
}

pub fn start_worker(ctx: &StateContext, req: &SpawnRequest, replace: bool) -> Result<(), String> {
    ctx.ensure_dir()?;
    let _ = std::fs::remove_file(ctx.last_error_path());

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let ready_name = format!(
        "{}.{}.{}",
        object_name("ready", ctx),
        std::process::id(),
        nonce
    );
    let ready_w = to_wide(&ready_name);
    let ready_h = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, ready_w.as_ptr()) })
        .ok_or_else(|| {
            format!("CreateEventW(ready) failed (Win32 error {})", unsafe {
                GetLastError()
            })
        })?;
    unsafe {
        ResetEvent(ready_h.raw());
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {}", e))?;

    let mut args: Vec<String> = vec![
        "__worker".to_string(),
        "--started".to_string(),
        req.started_unix.to_string(),
        "--ready".to_string(),
        ready_name,
    ];
    if let Some(dl) = req.deadline_unix {
        args.push("--deadline".to_string());
        args.push(dl.to_string());
    }
    if let Some(pid) = req.watch_pid {
        args.push("--pid".to_string());
        args.push(pid.to_string());
    }
    if req.display {
        args.push("--display".to_string());
    }
    if req.ac_only {
        args.push("--ac-only".to_string());
    }
    if req.away {
        args.push("--away".to_string());
    }
    if replace {
        args.push("--replace".to_string());
    }

    let proc_h = spawn_detached_process(&exe, &args)?;

    let handles = [ready_h.raw(), proc_h.raw()];
    let wait_ms = if replace { 8_000 } else { 5_000 };
    let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) };

    if wait == WAIT_OBJECT_0 {
        Ok(())
    } else if wait == WAIT_OBJECT_0 + 1 {
        let detail = take_last_error(ctx)
            .unwrap_or_else(|| "background worker exited before confirming power hold".to_string());
        Err(detail)
    } else if wait == WAIT_TIMEOUT {
        unsafe {
            TerminateProcess(proc_h.raw(), 1);
        }
        Err("timed out waiting for background worker handshake".to_string())
    } else {
        Err(format!(
            "WaitForMultipleObjects failed (Win32 error {})",
            unsafe { GetLastError() }
        ))
    }
}

fn spawn_detached_process(exe: &Path, args: &[String]) -> Result<OwnedHandle, String> {
    let app_w = to_wide(&exe.to_string_lossy());
    let cmdline = build_windows_cmdline(exe, args);

    let flags_with_breakaway =
        DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB;
    let flags_fallback = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;

    match try_create_process(&app_w, &cmdline, flags_with_breakaway) {
        Ok(h) => Ok(h),
        Err(err) if err == ERROR_ACCESS_DENIED => {
            try_create_process(&app_w, &cmdline, flags_fallback)
                .map_err(|e2| format!("CreateProcessW failed (Win32 error {})", e2))
        }
        Err(err) => Err(format!("CreateProcessW failed (Win32 error {})", err)),
    }
}

fn try_create_process(
    app_w: &[u16],
    cmdline: &str,
    creation_flags: u32,
) -> Result<OwnedHandle, u32> {
    let mut cmd_w = to_wide(cmdline);
    let mut si: STARTUPINFOW = unsafe { core::mem::zeroed() };
    si.cb = core::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { core::mem::zeroed() };

    let ok = unsafe {
        CreateProcessW(
            app_w.as_ptr(),
            cmd_w.as_mut_ptr(),
            null(),
            null(),
            0, // bInheritHandles = FALSE
            creation_flags,
            null(),
            null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    unsafe {
        if OwnedHandle::is_valid(pi.hThread) {
            CloseHandle(pi.hThread);
        }
    }
    OwnedHandle::new(pi.hProcess).ok_or(0)
}

fn build_windows_cmdline(exe: &Path, args: &[String]) -> String {
    let mut out = quote_windows_arg(&exe.to_string_lossy());
    for a in args {
        out.push(' ');
        out.push_str(&quote_windows_arg(a));
    }
    out
}

fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty()
        && !arg
            .bytes()
            .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'"'))
    {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

pub fn run_worker(ctx: &StateContext, args: &WorkerArgs) -> Result<(), String> {
    let res = run_worker_inner(ctx, args);
    if let Err(ref msg) = res {
        let _ = ctx.ensure_dir();
        write_last_error(&ctx.last_error_path(), msg);
    }
    res
}

fn run_worker_inner(ctx: &StateContext, args: &WorkerArgs) -> Result<(), String> {
    if let Some(dl) = args.deadline_unix {
        if dl <= now_unix() {
            return Err("session deadline has already passed".to_string());
        }
    }

    let mutex_w = to_wide(&object_name("mutex", ctx));
    let mutex_h = OwnedHandle::new(unsafe { CreateMutexW(null(), 0, mutex_w.as_ptr()) })
        .ok_or_else(|| {
            format!("CreateMutexW failed (Win32 error {})", unsafe {
                GetLastError()
            })
        })?;

    // Declared first so the mutex is always released last on every exit path.
    struct MutexReleaseGuard(HANDLE);
    impl Drop for MutexReleaseGuard {
        fn drop(&mut self) {
            unsafe {
                ReleaseMutex(self.0);
            }
        }
    }
    let mut _mutex_release: Option<MutexReleaseGuard> = None;

    if !args.replace {
        let acquire = unsafe { WaitForSingleObject(mutex_h.raw(), 0) };
        if acquire != WAIT_OBJECT_0 && acquire != WAIT_ABANDONED {
            return Err("another antidorm worker is already running".to_string());
        }
        _mutex_release = Some(MutexReleaseGuard(mutex_h.raw()));
    }

    let stop_w = to_wide(&object_name("stop", ctx));
    let stop_h = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, stop_w.as_ptr()) })
        .ok_or_else(|| {
            format!("CreateEventW(stop) failed (Win32 error {})", unsafe {
                GetLastError()
            })
        })?;
    if !args.replace {
        unsafe {
            ResetEvent(stop_h.raw());
        }
    }

    let watch_h = if let Some(pid) = args.watch_pid {
        let h = OwnedHandle::new(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) }).ok_or_else(
            || {
                let err = unsafe { GetLastError() };
                if err == ERROR_ACCESS_DENIED {
                    format!(
                        "process {} exists but cannot be watched (access denied)",
                        pid
                    )
                } else {
                    format!("process {} does not exist", pid)
                }
            },
        )?;
        if unsafe { WaitForSingleObject(h.raw(), 0) } == WAIT_OBJECT_0 {
            return Err(format!("process {} has already exited", pid));
        }
        Some(h)
    } else {
        None
    };

    super::check_power(args.ac_only)?;
    let hold = PowerHold::acquire(args.display, args.away)?;

    // CreateEventW leaves an existing event's state unchanged, so opening this
    // before handoff does not disturb the previous worker's held signal.
    let held_w = to_wide(&object_name("held", ctx));
    let held_h = OwnedHandle::new(unsafe { CreateEventW(null(), 1, 0, held_w.as_ptr()) })
        .ok_or_else(|| {
            format!("CreateEventW(held) failed (Win32 error {})", unsafe {
                GetLastError()
            })
        })?;

    let my_pid = std::process::id();
    let info = SessionInfo {
        pid: my_pid,
        inhibitor_pid: None,
        started_unix: args.started_unix,
        deadline_unix: args.deadline_unix,
        watch_pid: args.watch_pid,
        display: args.display,
        away: args.away,
        ac_only: args.ac_only,
        requests: hold.requests_csv(),
    };

    publish_session(ctx, &info, args.replace, || {
        // The old worker owns this event until it releases the mutex.
        if unsafe { SetEvent(stop_h.raw()) } == 0 {
            return Err("could not signal previous worker".into());
        }
        match unsafe { WaitForSingleObject(mutex_h.raw(), 4_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                _mutex_release = Some(MutexReleaseGuard(mutex_h.raw()));
                Ok(())
            }
            _ => Err("worker handoff failed; check antidorm status".into()),
        }
    })?;
    unsafe {
        ResetEvent(stop_h.raw());
        SetEvent(held_h.raw());
    }

    // Signal handshake completion to the parent CLI process.
    let ready_w = to_wide(&args.ready_token);
    if let Some(ready_h) =
        OwnedHandle::new(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, ready_w.as_ptr()) })
    {
        unsafe {
            SetEvent(ready_h.raw());
        }
    }

    // Block on OS handles; only AC-only sessions need periodic power checks.
    let mut handles = [stop_h.raw(), null_mut()];
    let count = if let Some(ref wh) = watch_h {
        handles[1] = wh.raw();
        2u32
    } else {
        1u32
    };

    loop {
        let timeout_ms = match args.deadline_unix {
            Some(dl) => {
                let now = now_unix();
                if now >= dl {
                    break;
                }
                let rem_secs = dl - now;
                let capped = rem_secs.min(60);
                (capped * 1_000) as u32
            }
            None => INFINITE,
        };

        let timeout_ms = if args.ac_only {
            timeout_ms.min(super::AC_CHECK_MS)
        } else {
            timeout_ms
        };
        let wait = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, timeout_ms) };
        if wait == WAIT_OBJECT_0 || (count == 2 && wait == WAIT_OBJECT_0 + 1) {
            break;
        } else if wait == WAIT_TIMEOUT {
            if super::check_power(args.ac_only).is_err() {
                break;
            }
            continue;
        } else {
            break;
        }
    }

    unsafe {
        ResetEvent(held_h.raw());
    }
    drop(held_h);
    drop(hold);

    if let Some(existing) = read_session(ctx) {
        if existing.pid == my_pid {
            remove_session_file(ctx);
        }
    }
    Ok(())
}

static CTRL_RECEIVED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> i32 {
    CTRL_RECEIVED.store(true, Ordering::SeqCst);
    // Return TRUE so antidorm stays alive long enough for the child process to finish
    // and for PowerHold::drop to cleanly clear the OS power request.
    1
}

pub fn run_foreground(fg: &crate::cli::RunCommandArgs) -> Result<i32, String> {
    let program = &fg.program;
    let args = &fg.args;
    let limit = fg.duration_secs.map(Duration::from_secs);
    let hold = PowerHold::acquire(fg.display, fg.away)?;
    CTRL_RECEIVED.store(false, Ordering::SeqCst);
    unsafe {
        SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
    }

    let mut child = Command::new(program)
        .args(args)
        .spawn()
        .map_err(|e| format!("failed to start '{}': {}", program, e))?;

    let status = super::with_hold((hold, crate::foreground::register()), limit, || {
        child.wait()
    })
    .map_err(|e| format!("failed waiting for '{}': {}", program, e))?;

    unsafe {
        SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
    }

    Ok(status.code().unwrap_or(1))
}

pub fn process_exists(pid: u32) -> bool {
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if let Some(h) = OwnedHandle::new(raw) {
        unsafe { WaitForSingleObject(h.raw(), 0) == WAIT_TIMEOUT }
    } else {
        unsafe { GetLastError() == ERROR_ACCESS_DENIED }
    }
}

pub fn query_power_source() -> PowerSource {
    let mut sps: SYSTEM_POWER_STATUS = unsafe { core::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut sps) };
    if ok == 0 {
        return PowerSource::Unknown;
    }

    let no_battery = (sps.BatteryFlag & 128) != 0;
    let charging = (sps.BatteryFlag & 8) != 0;
    let pct = if no_battery || sps.BatteryLifePercent > 100 {
        None
    } else {
        Some(sps.BatteryLifePercent)
    };

    match sps.ACLineStatus {
        1 => PowerSource::Ac {
            battery_percent: pct,
            charging,
        },
        0 => PowerSource::Battery {
            battery_percent: pct,
        },
        _ => PowerSource::Unknown,
    }
}

pub fn query_last_standby() -> StandbyEvent {
    let mut cmd = Command::new("wevtutil");
    cmd.creation_flags(CREATE_NO_WINDOW).args([
        "qe",
        "System",
        "/q:*[System[Provider[@Name='Microsoft-Windows-Kernel-Power'] and (EventID=42 or EventID=506)]]",
        "/c:1",
        "/rd:true",
        "/f:xml",
    ]);

    let Some((ok, xml)) = run_command_with_timeout(cmd, Duration::from_millis(1800), 64 * 1024)
    else {
        return StandbyEvent::Unknown;
    };

    if !ok {
        return StandbyEvent::Unknown;
    }

    let trimmed = xml.trim();
    if trimmed.is_empty() {
        return StandbyEvent::NoneRecorded;
    }

    parse_wevtutil_xml(trimmed)
}

fn parse_wevtutil_xml(xml: &str) -> StandbyEvent {
    let time_str = extract_attr(xml, "SystemTime");
    let event_id = extract_tag(xml, "EventID").and_then(|s| s.parse::<u32>().ok());

    let Some(ts) = time_str.and_then(parse_iso8601_utc_to_unix) else {
        return StandbyEvent::Unknown;
    };

    let note = if event_id == Some(506) {
        Some("event 506: on Modern Standby this also fires when the screen turns off".to_string())
    } else {
        None
    };

    StandbyEvent::Recorded {
        unix_secs: ts,
        note,
    }
}

fn extract_attr<'a>(xml: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{}=", attr);
    let start = xml.find(&needle)? + needle.len();
    let rest = &xml[start..];
    let quote = rest.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let inner = &rest[1..];
    let end = inner.find(quote)?;
    Some(&inner[..end])
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{}", tag);
    let start = xml.find(&open)? + open.len();
    let rest = &xml[start..];
    let gt = rest.find('>')? + 1;
    let after = &rest[gt..];
    let close = format!("</{}>", tag);
    let end = after.find(&close)?;
    Some(after[..end].trim())
}

const BATTERY_LIMIT: &str = "Modern Standby: on battery, Windows ends system and execution requests 5 minutes after the system sleep timeout expires.";

pub fn platform_warnings(_power: &PowerSource, away: bool) -> Vec<String> {
    let mut warnings = vec![
        "Closing the lid, pressing the power button or choosing Sleep may override the request."
            .to_string(),
    ];

    if is_modern_standby() == Some(true) {
        warnings.push(BATTERY_LIMIT.to_string());
        if away {
            warnings.push(
                "Away mode (--away) has no effect on Modern Standby (S0 Low Power Idle) systems."
                    .to_string(),
            );
        }
    }

    warnings
}

pub fn battery_warning(power: &PowerSource) -> Option<&'static str> {
    (matches!(power, PowerSource::Battery { .. }) && is_modern_standby() == Some(true))
        .then_some(BATTERY_LIMIT)
}

pub fn away_mode_warning_if_applicable() -> Option<&'static str> {
    (is_modern_standby() == Some(true))
        .then_some("Warning: --away has no effect on Modern Standby (S0 Low Power Idle) machines.")
}

fn default_install_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Programs").join("antidorm"))
}

fn normalize_win_path(p: &Path) -> String {
    let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut s = canonical.to_string_lossy().to_ascii_lowercase();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    while s.ends_with('\\') || s.ends_with('/') {
        s.pop();
    }
    s
}

pub fn uninstall_binary_and_path(quiet: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {}", e))?;
    let Some(default_dir) = default_install_dir() else {
        if !quiet {
            out!(
                "Binary was not removed because LOCALAPPDATA is unset (running from {}).",
                exe.display()
            );
        }
        return Ok(());
    };

    let exe_parent = exe.parent().unwrap_or_else(|| Path::new(""));
    if normalize_win_path(exe_parent) != normalize_win_path(&default_dir) {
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

    // Remove the default install directory from the user PATH in HKCU\Environment.
    let removed_path = remove_from_user_path(&default_dir)?;

    // Schedule silent self-deletion of the running binary and empty install directory.
    schedule_self_delete(&exe, &default_dir)?;

    if !quiet {
        if removed_path {
            out!(
                "Removed {} from user PATH (restart open terminals to pick up the change).",
                default_dir.display()
            );
        }
        out!("Scheduled removal of {}.", exe.display());
    }
    Ok(())
}

fn remove_from_user_path(target_dir: &Path) -> Result<bool, String> {
    let subkey = to_wide("Environment");
    let value_name = to_wide("Path");
    let mut hkey: HKEY = null_mut();

    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ | KEY_WRITE,
            &mut hkey,
        )
    };
    if status != 0 {
        return Err(format!(
            "failed to open HKCU\\Environment (Win32 error {})",
            status
        ));
    }

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let _guard = RegKeyGuard(hkey);

    let mut reg_type: REG_VALUE_TYPE = 0;
    let mut byte_len: u32 = 0;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            &mut reg_type,
            null_mut(),
            &mut byte_len,
        )
    };
    if q1 != 0 || byte_len == 0 {
        return Ok(false);
    }

    let u16_len = (byte_len as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut byte_len,
        )
    };
    if q2 != 0 {
        return Err(format!("failed to read user PATH (Win32 error {})", q2));
    }

    while buf.last() == Some(&0) {
        buf.pop();
    }
    let current = String::from_utf16_lossy(&buf);
    let target_norm = normalize_win_path(target_dir);

    let mut kept = Vec::new();
    let mut removed = false;
    for entry in current.split(';') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut entry_norm = trimmed.to_ascii_lowercase();
        while entry_norm.ends_with('\\') || entry_norm.ends_with('/') {
            entry_norm.pop();
        }
        if entry_norm == target_norm {
            removed = true;
        } else {
            kept.push(trimmed);
        }
    }

    if !removed {
        return Ok(false);
    }

    let updated = kept.join(";");
    let updated_w = to_wide(&updated);
    let save_type = if reg_type == REG_EXPAND_SZ {
        REG_EXPAND_SZ
    } else {
        REG_SZ
    };
    let s = unsafe {
        RegSetValueExW(
            hkey,
            value_name.as_ptr(),
            0,
            save_type,
            updated_w.as_ptr() as *const u8,
            (updated_w.len() * 2) as u32,
        )
    };
    if s != 0 {
        return Err(format!("failed to update user PATH (Win32 error {})", s));
    }

    let env_w = to_wide("Environment");
    let mut _result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0 as WPARAM,
            env_w.as_ptr() as LPARAM,
            SMTO_ABORTIFHUNG,
            2_000,
            &mut _result,
        );
    }
    Ok(true)
}

fn schedule_self_delete(exe: &Path, install_dir: &Path) -> Result<(), String> {
    let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
    let exe_str = exe.to_string_lossy().replace('"', "");
    let dir_str = install_dir.to_string_lossy().replace('"', "");
    let cmd_arg = format!(
        "/C ping 127.0.0.1 -n 2 > NUL & del /F /Q \"{}\" & rmdir \"{}\" 2>NUL",
        exe_str, dir_str
    );

    let app_w = to_wide(&comspec);
    let full_cmd = format!("\"{}\" {}", comspec, cmd_arg);
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    try_create_process(&app_w, &full_cmd, flags)
        .map(|_| ())
        .map_err(|e| format!("failed to schedule binary removal (Win32 error {})", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_distinguishes_unknown_and_disabled_timeouts() {
        assert_eq!(plan_timeouts(&PowerSource::Unknown), (None, None));
        assert_eq!(timeout_label(None), "unknown");
        assert_eq!(timeout_label(Some(0)), "never");
        assert_eq!(timeout_label(Some(90)), "1m 30s");
    }

    #[test]
    fn modern_standby_warning_uses_sleep_timeout_as_its_baseline() {
        let battery = PowerSource::Battery {
            battery_percent: Some(80),
        };
        let ac = PowerSource::Ac {
            battery_percent: None,
            charging: false,
        };
        let expected = "5 minutes after the system sleep timeout";
        for power in [&battery, &ac, &PowerSource::Unknown] {
            let warnings = platform_warnings(power, false);
            if is_modern_standby() == Some(true) {
                assert!(warnings.iter().any(|w| w.contains(expected)));
            } else {
                assert!(!warnings.iter().any(|w| w.contains("5 minutes")));
            }
        }
        assert!(battery_warning(&ac).is_none());
        if is_modern_standby() == Some(true) {
            assert!(battery_warning(&battery).unwrap().contains(expected));
        }
    }

    #[test]
    fn parses_wevtutil_event_506() {
        let xml = "<Event><System><Provider Name='Microsoft-Windows-Kernel-Power'/><EventID>506</EventID><TimeCreated SystemTime='2026-12-22T21:15:03.1234567Z'/></System></Event>";
        let ev = parse_wevtutil_xml(xml);
        match ev {
            StandbyEvent::Recorded { unix_secs, note } => {
                assert_eq!(unix_secs, 1_797_974_103);
                assert!(note.is_some());
            }
            other => panic!("unexpected event: {:?}", other),
        }
    }

    #[test]
    fn parses_wevtutil_event_42() {
        let xml = "<Event><System><EventID>42</EventID><TimeCreated SystemTime='2026-12-22T21:15:03.0000000Z'/></System></Event>";
        let ev = parse_wevtutil_xml(xml);
        assert_eq!(
            ev,
            StandbyEvent::Recorded {
                unix_secs: 1_797_974_103,
                note: None,
            }
        );
    }
}
