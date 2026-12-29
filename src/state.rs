use std::fs;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

pub const SESSION_FILE_NAME: &str = "session.txt";
pub const LAST_ERROR_FILE_NAME: &str = "last_error.txt";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateContext {
    pub state_dir: PathBuf,
    pub instance: Option<String>,
}

impl StateContext {
    pub fn from_env() -> Result<Self, String> {
        let state_dir = resolve_state_dir()?;
        let instance = std::env::var("ANTIDORM_INSTANCE")
            .ok()
            .map(|s| sanitize_instance(&s))
            .filter(|s| !s.is_empty());
        Ok(Self {
            state_dir,
            instance,
        })
    }

    pub fn ensure_dir(&self) -> Result<(), String> {
        fs::create_dir_all(&self.state_dir).map_err(|e| {
            format!(
                "failed to create state directory '{}': {}",
                self.state_dir.display(),
                e
            )
        })
    }

    pub fn session_path(&self) -> PathBuf {
        self.state_dir.join(SESSION_FILE_NAME)
    }

    pub fn last_error_path(&self) -> PathBuf {
        self.state_dir.join(LAST_ERROR_FILE_NAME)
    }

    #[cfg(unix)]
    pub fn lock_path(&self) -> PathBuf {
        match &self.instance {
            Some(inst) => self.state_dir.join(format!("antidorm.{}.lock", inst)),
            None => self.state_dir.join("antidorm.lock"),
        }
    }

    pub fn remove_owned_files(&self) -> Vec<String> {
        let mut removed = Vec::new();
        let mut candidates = vec![self.session_path(), self.last_error_path()];
        #[cfg(unix)]
        candidates.push(self.lock_path());
        #[cfg(not(unix))]
        candidates.push(self.state_dir.join("antidorm.lock"));

        for path in candidates {
            if path.exists() && fs::remove_file(&path).is_ok() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    removed.push(name.to_string());
                }
            }
        }

        // Remove any stale atomic temp files created by antidorm itself
        if let Ok(entries) = fs::read_dir(&self.state_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with("session.txt.tmp.") && fs::remove_file(entry.path()).is_ok()
                    {
                        removed.push(name.to_string());
                    }
                }
            }
        }

        // Only remove state_dir if completely empty (never touch unrelated files)
        let _ = fs::remove_dir(&self.state_dir);
        removed
    }
}

fn sanitize_instance(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn resolve_state_dir() -> Result<PathBuf, String> {
    if let Ok(custom) = std::env::var("ANTIDORM_STATE_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| "LOCALAPPDATA environment variable is not set".to_string())?;
        Ok(PathBuf::from(base).join("antidorm"))
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| "HOME environment variable is not set".to_string())?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("antidorm"))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join("antidorm"));
            }
        }
        let home = std::env::var_os("HOME")
            .ok_or_else(|| "HOME environment variable is not set".to_string())?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("antidorm"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub pid: u32,
    pub inhibitor_pid: Option<u32>,
    pub started_unix: u64,
    pub deadline_unix: Option<u64>,
    pub watch_pid: Option<u32>,
    pub display: bool,
    pub away: bool,
    pub ac_only: bool,
    pub requests: String,
}

impl SessionInfo {
    pub fn to_kv_string(&self) -> String {
        let mut out = String::new();
        out.push_str("version=1\n");
        out.push_str(&format!("pid={}\n", self.pid));
        if let Some(ipid) = self.inhibitor_pid {
            out.push_str(&format!("inhibitor_pid={}\n", ipid));
        }
        out.push_str(&format!("started_unix={}\n", self.started_unix));
        if let Some(dl) = self.deadline_unix {
            out.push_str(&format!("deadline_unix={}\n", dl));
        }
        if let Some(wp) = self.watch_pid {
            out.push_str(&format!("watch_pid={}\n", wp));
        }
        out.push_str(&format!("display={}\n", self.display));
        out.push_str(&format!("away={}\n", self.away));
        // Omit the default to keep existing version 1 session files valid.
        if self.ac_only {
            out.push_str("ac_only=true\n");
        }
        out.push_str(&format!("requests={}\n", self.requests));
        out
    }

    pub fn parse_kv(text: &str) -> Option<Self> {
        let mut pid: Option<u32> = None;
        let mut inhibitor_pid: Option<u32> = None;
        let mut started_unix: Option<u64> = None;
        let mut deadline_unix: Option<u64> = None;
        let mut watch_pid: Option<u32> = None;
        let mut display = false;
        let mut away = false;
        let mut ac_only = false;
        let mut requests = String::new();

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            let v = v.trim();
            match k {
                "version" => {}
                "pid" => pid = Some(v.parse().ok()?),
                "inhibitor_pid" => {
                    if !v.is_empty() {
                        inhibitor_pid = Some(v.parse().ok()?);
                    }
                }
                "started_unix" => started_unix = Some(v.parse().ok()?),
                "deadline_unix" => {
                    if !v.is_empty() {
                        deadline_unix = Some(v.parse().ok()?);
                    }
                }
                "watch_pid" => {
                    if !v.is_empty() {
                        watch_pid = Some(v.parse().ok()?);
                    }
                }
                "display" => display = v == "true",
                "away" => away = v == "true",
                "ac_only" => ac_only = v == "true",
                "requests" => requests = v.to_string(),
                _ => {}
            }
        }

        Some(Self {
            pid: pid?,
            inhibitor_pid,
            started_unix: started_unix?,
            deadline_unix,
            watch_pid,
            display,
            away,
            ac_only,
            requests,
        })
    }
}

// Publish only after the OS hold is live. If taking ownership fails, restore
// metadata only for the worker still holding the previous session, never restart it.
pub fn publish_session(
    ctx: &StateContext,
    info: &SessionInfo,
    replace: bool,
    takeover: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    publish_session_with_status(ctx, info, replace, takeover, |ctx| {
        crate::platform::query_live_status(ctx).active
    })
}

fn publish_session_with_status(
    ctx: &StateContext,
    info: &SessionInfo,
    replace: bool,
    takeover: impl FnOnce() -> Result<(), String>,
    old_worker_active: impl Fn(&StateContext) -> bool,
) -> Result<(), String> {
    if info
        .deadline_unix
        .is_some_and(|end| end <= crate::time_util::now_unix())
    {
        return Err("session deadline has already passed".into());
    }
    let previous = if replace {
        if !old_worker_active(ctx) {
            return Err("previous session ended during update".into());
        }
        fs::read(ctx.session_path()).ok()
    } else {
        None
    };
    let candidate = info.to_kv_string();
    write_session_bytes_atomic(ctx, candidate.as_bytes())?;
    if replace {
        if let Err(err) = takeover() {
            // Compare the exact bytes, including fields unknown to this version.
            if fs::read(ctx.session_path()).ok().as_deref() == Some(candidate.as_bytes()) {
                if let Some(bytes) = previous.filter(|_| old_worker_active(ctx)) {
                    write_session_bytes_atomic(ctx, &bytes)?;
                } else {
                    remove_session_file(ctx);
                }
            }
            return Err(err);
        }
    }
    Ok(())
}

fn write_session_bytes_atomic(ctx: &StateContext, bytes: &[u8]) -> Result<(), String> {
    ctx.ensure_dir()?;
    let target = ctx.session_path();
    let tmp = ctx
        .state_dir
        .join(format!("session.txt.tmp.{}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("failed to write '{}': {}", tmp.display(), e))?;
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to move session file into place '{}': {}",
            target.display(),
            e
        ));
    }
    Ok(())
}

pub fn read_session(ctx: &StateContext) -> Option<SessionInfo> {
    let text = fs::read_to_string(ctx.session_path()).ok()?;
    SessionInfo::parse_kv(&text)
}

// A truncated record can still parse as an indefinite session. Only inherit
// settings or report a deadline from a complete worker-written record.
pub fn read_complete_session(ctx: &StateContext) -> Option<SessionInfo> {
    let text = fs::read_to_string(ctx.session_path()).ok()?;
    let info = SessionInfo::parse_kv(&text)?;
    (text == info.to_kv_string()).then_some(info)
}

pub fn remove_session_file(ctx: &StateContext) {
    let _ = fs::remove_file(ctx.session_path());
}

#[cfg(windows)]
pub fn write_last_error(path: &Path, msg: &str) {
    let _ = fs::write(path, msg);
}

#[cfg(windows)]
pub fn take_last_error(ctx: &StateContext) -> Option<String> {
    let path = ctx.last_error_path();
    let msg = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_takeover_preserves_replacement_record_without_resurrecting_old_worker() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir =
            std::env::temp_dir().join(format!("antidorm-handoff-{}-{nonce}", std::process::id()));
        fs::create_dir(&state_dir).unwrap();
        let ctx = StateContext {
            state_dir: state_dir.clone(),
            instance: Some("regression".into()),
        };
        let old = SessionInfo {
            pid: 777,
            inhibitor_pid: None,
            started_unix: 10,
            deadline_unix: None,
            watch_pid: None,
            display: false,
            away: false,
            ac_only: false,
            requests: "SystemRequired".into(),
        };
        let candidate = SessionInfo {
            started_unix: 20,
            ..old.clone()
        };
        let competing = SessionInfo {
            started_unix: 30,
            ..old.clone()
        };
        write_session_bytes_atomic(&ctx, old.to_kv_string().as_bytes()).unwrap();

        let status_checks = std::cell::Cell::new(0);
        let result = publish_session_with_status(
            &ctx,
            &candidate,
            true,
            || {
                write_session_bytes_atomic(&ctx, competing.to_kv_string().as_bytes()).unwrap();
                Err("takeover rejected".into())
            },
            |_| {
                status_checks.set(status_checks.get() + 1);
                status_checks.get() == 1
            },
        );

        assert_eq!(result.unwrap_err(), "takeover rejected");
        assert_eq!(status_checks.get(), 1);
        assert_eq!(read_session(&ctx), Some(competing));

        // When the candidate is still ours, restore only a live predecessor.
        for alive in [true, false] {
            write_session_bytes_atomic(&ctx, old.to_kv_string().as_bytes()).unwrap();
            let running = std::cell::Cell::new(true);
            let result = publish_session_with_status(
                &ctx,
                &candidate,
                true,
                || {
                    running.set(alive);
                    Err("takeover rejected".into())
                },
                |_| running.get(),
            );
            assert_eq!(result.unwrap_err(), "takeover rejected");
            assert_eq!(read_session(&ctx).as_ref(), alive.then_some(&old));
        }
        fs::remove_dir(state_dir).unwrap();
    }

    #[test]
    fn roundtrips_session_info() {
        let info = SessionInfo {
            pid: 1234,
            inhibitor_pid: Some(1235),
            started_unix: 1_700_000_000,
            deadline_unix: Some(1_700_003_600),
            watch_pid: Some(999),
            display: true,
            away: false,
            ac_only: true,
            requests: "SystemRequired,ExecutionRequired,DisplayRequired".to_string(),
        };
        let encoded = info.to_kv_string();
        let decoded = SessionInfo::parse_kv(&encoded).unwrap();
        assert_eq!(info, decoded);
    }

    #[test]
    fn rejects_corrupt_session() {
        assert!(SessionInfo::parse_kv("not valid kv").is_none());
        assert!(SessionInfo::parse_kv("pid=abc\nstarted_unix=10").is_none());
        assert!(SessionInfo::parse_kv("").is_none());
    }
}
